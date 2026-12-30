// SPDX-License-Identifier: GPL-3.0-or-later
//! The strategy AI (`CGdAiMain`, docs/spec/AI-01.md): clans, their goals, the goals' groups and
//! the groups' activities, run once a second for every unowned figure that belongs to a clan.
//!
//! - **Clans** (AI-01-03): a figure joins the clan its placement or spawn names (clan 0 for
//!   animals); each clan has one strategy with the race of its first member and a member set.
//! - **Goals** (AI-01-04): the clan's `Ai.lua` table names the goal; without one the race row's
//!   `AIFlags` does. Every goal keeps a *pool* group that new members join and splits the pool into
//!   groups of its own kind ([`goals`]).
//! - **Groups** (AI-01-05): members, a leader, and an activity that runs for each member in turn
//!   and orders it about ([`activities`]).
//!
//! The pass runs on ticks 11, 21, ... (the scheduler's counter wraps after ten calls, AI-01-02),
//! before the battle AI and the figure jobs (CORE-01-06 stage 1). Clans run in ascending id,
//! groups in ascending id, members in ascending figure index; every random draw comes from the
//! world's stream in that order.

mod activities;
pub(crate) mod attack_target;
pub mod computers;
pub use computers::FREE_GAME_PLATFORM;
mod engagement;
mod goals;
mod retreat;
pub mod save;
pub mod script;
mod sightline;
mod sync;

use std::collections::{BTreeMap, BTreeSet};

pub use activities::{Activity, Lookout, Scout};
pub use computers::{ComputerSeat, ComputerSeats, DEFAULT_LEVEL};
pub use engagement::{CombatGroup, CombatMusic, CombatStatus};
pub use goals::{Agressive, Defensive, GoalDetail, LookoutPost, ScriptGoal};
pub use script::{AiScript, AiTable, AiValue, FreeGameRaid};
pub(crate) use sightline::{sweep_grid, Sweep};
pub use sightline::{SightField, EYE, TOWER_EYE};

use crate::figure::{figure_flags, Cell, Figure};
use crate::job::{job_flags, JobId, JobRecord};
use crate::path::Occupant;
use crate::world::World;

/// Ticks between two strategy passes: the `sim.ai_period` rule (the world's `Rules`).
/// Faction number of the animals (race row `Faction`): their clan is 0.
pub const ANIMAL_FACTION: u16 = 4;
/// The second faction clan 0 takes when figure flag 0x10000 is set (0x006CD2B0).
const CLAN_ZERO_FACTION_ALT: u16 = 0x12;
/// The clan of the campaign player (28 + the player's race byte 0).
pub const PLAYER_CLAN: u8 = 28;
/// The owner id of the player clan 28 stands for (the player whose race byte is 0; slot 21 of
/// the Agressive goal, 0x00770BF0). [trace T-001: the hero's owner is 1, its clan 28.]
pub const CAMPAIGN_PLAYER: u16 = 1;
/// The highest clan id a strategy can have.
pub const MAX_AI_CLAN: u8 = 27;
/// Figure flag 0x10000: only factions 4 and 0x12 join clan 0 (0x006CD2B0).
const CLAN_ZERO_ONLY: u32 = 0x0001_0000;
/// Figure flag bit 24 (from the unit row, 0x006F6082): such a figure gets no clan of its own
/// choosing; only an explicit clan takes it. [trace T-001: the 28 unowned clan-0 figures with
/// it have activity 0 and no group leader at tick 26, the clan-10 citizens that carry it stroll.]
/// The engine's test is the GameData set at `+0x48` (0x0066C790), taken here to be the same units.
const NO_AUTO_CLAN: u32 = 0x0100_0000;
/// The race byte of clan 0's strategy (`NewAi(0, 0xFF)`).
const ANY_RACE: u8 = 0xFF;
/// Figure flag 0x20000: a tower, never a target (record +20 bit 17).
pub(crate) const NOT_TARGETABLE: u32 = crate::figure::figure_flags::TOWER;

/// What the sight pass keeps per figure between looks: the friends and the enemies it perceived.
/// The engine's own per-figure battle lists (save chunk `0x39`) are a different pair (the vectors
/// at `+0x4F04` and `+0xACD0` of `CGdAiBattleDevelopement`); their composition is not read
/// (AI-01-20). A look makes these lists anew; this crate's `OFAI` trailer carries them
/// (`ai/save.rs`) so a reload continues the same lists, while a retail or older payload starts
/// with empty lists until each figure's next look (at most one `sim.sight_stride` = 16 ticks).
/// The engine saves its own per-figure vectors at `+0x4F04`/`+0xACD0` in chunk `0x39` (writer
/// `0x006CAFB6`, reader `0x006CAE4B`) and restores them on load. **Order (SIM171-OPEN,
/// FIG-JOB-59):** each list is in the look's visit order (the area iterator's 8x8-cell blocks,
/// block row outermost, block column inside, figure id inside a block), which is the order the
/// battle check walks them in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SightLists {
    /// The friends the figure perceived on its last look.
    pub friends: BTreeMap<u16, Vec<u16>>,
    /// The enemies it reacted to on its last look.
    pub seen: BTreeMap<u16, Vec<u16>>,
    /// The player-owned figures a scout perceived on its last look (AI-01-11's report, the
    /// player-facing yellow signal; UI-01-54). Not saved: it is rebuilt on the scout's next look.
    pub scout_seen: BTreeMap<u16, Vec<u16>>,
}

impl SightLists {
    pub fn friends_of(&self, index: u16) -> &[u16] {
        self.friends.get(&index).map_or(&[], Vec::as_slice)
    }

    pub fn seen_by(&self, index: u16) -> &[u16] {
        self.seen.get(&index).map_or(&[], Vec::as_slice)
    }

    /// The player-owned figures the scout `index` reported on its last look.
    pub fn scout_seen_by(&self, index: u16) -> &[u16] {
        self.scout_seen.get(&index).map_or(&[], Vec::as_slice)
    }

    /// Every scout with a report, in figure order.
    pub fn scout_reports(&self) -> impl Iterator<Item = (u16, &[u16])> + '_ {
        self.scout_seen
            .iter()
            .map(|(index, figures)| (*index, figures.as_slice()))
    }

    pub(crate) fn clear(&mut self, index: u16) {
        self.friends.remove(&index);
        self.seen.remove(&index);
        self.scout_seen.remove(&index);
    }

    pub(crate) fn set_friends(&mut self, index: u16, list: Vec<u16>) {
        if list.is_empty() {
            self.friends.remove(&index);
        } else {
            self.friends.insert(index, list);
        }
    }

    pub(crate) fn set_seen(&mut self, index: u16, list: Vec<u16>) {
        if list.is_empty() {
            self.seen.remove(&index);
        } else {
            self.seen.insert(index, list);
        }
    }

    pub(crate) fn set_scout_seen(&mut self, index: u16, list: Vec<u16>) {
        if list.is_empty() {
            self.scout_seen.remove(&index);
        } else {
            self.scout_seen.insert(index, list);
        }
    }
}

/// AI flag byte (record +510) bits.
pub mod ai_flags {
    /// Alarmed (0x006B6720).
    pub const ALARMED: u8 = 0x01;
    /// A scout (set by the scout selector 0x0076D5E0, cleared on dissolving).
    pub const SCOUT: u8 = 0x40;
    /// Set on both figures of a hostile pair that see each other (0x006CB260 in 0x007635D3).
    pub const SEEN: u8 = 0x20;
    /// Cleared by every AI order (0x006FA3CE).
    pub const ORDER_CLEARS: u8 = 0x88;
}

/// Group results and node states (0x00779B90, 0x0077A000).
pub mod status {
    pub const FITS: u8 = 0;
    pub const TOO_BIG: u8 = 2;
    pub const TOO_SMALL: u8 = 3;
    pub const NEW: u8 = 4;
    pub const GOING_ON: u8 = 5;
    pub const DONE: u8 = 6;
}

/// The goals a clan can follow (`AiHelper.lua`; SetStrategyGoal 0x007683F0).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GoalKind {
    Default,
    Idle,
    Nomadic,
    Agressive,
    Defensive,
    Script,
    AgressiveMp,
    DefensiveMp,
    None,
}

impl GoalKind {
    /// The goal for a number from `Ai.lua` or a script command; `None` for 2 (StrollAlong, "no
    /// longer supported") and values above 9.
    pub fn from_number(n: u32) -> Option<GoalKind> {
        Some(match n {
            0 => GoalKind::Default,
            1 => GoalKind::Idle,
            3 => GoalKind::Nomadic,
            4 => GoalKind::Agressive,
            5 => GoalKind::Defensive,
            6 => GoalKind::Script,
            7 => GoalKind::AgressiveMp,
            8 => GoalKind::DefensiveMp,
            9 => GoalKind::None,
            _ => return None,
        })
    }

    /// The goal's number (`kGdAiGoal*`, the inverse of [`GoalKind::from_number`]).
    pub fn number(self) -> u32 {
        match self {
            GoalKind::Default => 0,
            GoalKind::Idle => 1,
            GoalKind::Nomadic => 3,
            GoalKind::Agressive => 4,
            GoalKind::Defensive => 5,
            GoalKind::Script => 6,
            GoalKind::AgressiveMp => 7,
            GoalKind::DefensiveMp => 8,
            GoalKind::None => 9,
        }
    }

    /// The goal a race's `AIFlags` stands for when `Ai.lua` names none (0x00768AF0).
    pub fn of_race_flags(flags: Option<u16>) -> GoalKind {
        match flags {
            None => GoalKind::Idle,
            Some(2) => GoalKind::Idle,
            Some(4) | Some(8) => GoalKind::Nomadic,
            Some(0x10) => GoalKind::Agressive,
            Some(0x40) => GoalKind::Script,
            Some(_) => GoalKind::Default,
        }
    }
}

/// An area in cells, inclusive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Area {
    pub min: Cell,
    pub max: Cell,
}

impl Area {
    pub fn contains(&self, c: Cell) -> bool {
        (self.min.x..=self.max.x).contains(&c.x) && (self.min.y..=self.max.y).contains(&c.y)
    }
}

/// The clan's home point (AI-01-12): `(0, 0)` = none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HomePoint {
    pub cell: Cell,
    pub range: u8,
}

impl Default for HomePoint {
    fn default() -> Self {
        HomePoint {
            cell: Cell::default(),
            range: 10,
        }
    }
}

/// One group of a goal (`CGdAiGroup`).
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// The goal's purpose for it (7 idle/stroll, 5 scouts, 8 attack, 2 script; 0 the pool).
    pub kind: u8,
    pub size: u8,
    pub members: BTreeSet<u16>,
    pub leader: u16,
    pub leader_cell: Cell,
    pub leader_speed: u16,
    /// The node state the goal keeps for it (last activity result or size status).
    pub status: u8,
    /// The leader's last activity result.
    pub result: u8,
    /// A member was alarmed (group `+0x34`).
    pub alarmed: bool,
    pub activity: Activity,
    /// The formation the group's attack members walk in (group `+0x68`, 0x00775810 /
    /// 0x00772AE0 store the id `CreateFormation(1)` returns); 0 for none.
    pub formation: u16,
}

impl Group {
    fn new(kind: u8, size: u8, activity: Activity) -> Group {
        Group {
            kind,
            size,
            members: BTreeSet::new(),
            leader: 0,
            leader_cell: Cell::default(),
            leader_speed: 0,
            status: status::NEW,
            result: 0,
            alarmed: false,
            activity,
            formation: 0,
        }
    }

    /// 0x00779B90.
    fn size_status(&self) -> u8 {
        let n = self.members.len();
        let size = usize::from(self.size);
        if n > size {
            status::TOO_BIG
        } else if n < size {
            status::TOO_SMALL
        } else {
            status::FITS
        }
    }
}

/// A clan's goal with its groups.
#[derive(Clone, Debug, PartialEq)]
pub struct Goal {
    pub kind: GoalKind,
    /// The id of the pool group.
    pub pool: u8,
    pub groups: BTreeMap<u8, Group>,
    /// The size new groups get (`+0x30`).
    pub group_size: u8,
    pub initialized: bool,
    /// A byte the goal counts up on every join (slot 5, `+0x28`); it wraps and nothing reads it
    /// but the save (SAVE-01-T7).
    pub joins: u8,
    pub detail: goals::GoalDetail,
}

/// One clan's strategy.
#[derive(Clone, Debug, PartialEq)]
pub struct Clan {
    /// The race of its first member (0xFF for clan 0); a race of 0 never runs.
    pub race: u8,
    pub members: BTreeSet<u16>,
    pub home: HomePoint,
    /// The clan its goal fights (0 = none), what the sight pass alarms on (AI-01-16).
    pub enemy: u8,
    pub goal: Goal,
}

/// A queued `ClanAttack` for a Script clan (AI-01-13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClanAttackRequest {
    pub number: u16,
    pub target: Cell,
    pub run: bool,
}

/// The strategy AI's state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StrategyAi {
    /// Off until the game arms it (tests of other rules keep their figures still).
    pub enabled: bool,
    /// The platform's `Ai.lua` tables.
    pub script: AiScript,
    pub clans: BTreeMap<u8, Clan>,
    /// Which clan each member figure is in.
    pub member_of: BTreeMap<u16, u8>,
    /// The last `AttackWave` request (`CGdAiMain+0x200`), cleared after each pass (AI-01-15).
    pub attack_wave: Option<(u8, u8, u8)>,
    /// Clan entries without a strategy (id -> race byte): a save can hold them (SAVE-01-T7).
    pub vacant: BTreeMap<u8, u8>,
    /// Figures that were in the world when a save was loaded. The engine joins a figure to its
    /// clan only when the figure is made, and a load makes none, so these never join one (the
    /// clan-0 animals of a retail save stay out of the AI, SAVE-01-T7).
    pub settled: BTreeSet<u16>,
    /// Set by a load (`CGdAiMain+0x20`): the next AI call drops the vacant entries of race 0
    /// (0x006CD430 -> 0x006CD220).
    pub first_trigger: bool,
    /// A save was loaded without this crate's trailer: the members go back into their clans on
    /// the next AI call, before anything else runs (the engine does it at the end of the load,
    /// 0x00677AD0 -> 0x006CD720; nothing runs in between, and a save made before that call keeps
    /// the source's figure records).
    pub rebuild_pending: bool,
    /// The sight pass's friend and seen-enemy lists, which its retreat reads (AI-01-20).
    pub sight: SightLists,
    /// The free game's computer seats (AI-01-27, AI-02): empty unless a free game adds one, so
    /// the campaign and T-001 keep the conventional clans only.
    pub computers: ComputerSeats,
}

/// What an activity needs to know about its clan.
#[derive(Clone, Debug)]
pub(crate) struct ClanView {
    pub id: u8,
    pub home: HomePoint,
    pub enemy: u8,
    /// The Agressive clan's NoScoutAreas.
    pub no_scout: Vec<Area>,
}

/// A figure the AI may act on: a used slot, not dead and not reserved (0x005BE4D0).
pub(crate) fn valid(f: &Figure) -> bool {
    !f.is_free() && f.flags & (figure_flags::DEAD | figure_flags::RESERVED_ONLY) == 0
}

/// What the engine's clan rule (the auto clan 0x006CD2B0) does with a figure that has no clan
/// of its own choosing: join a strategy clan, write only the clan byte, or leave it untouched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClanAssign {
    /// Join this clan's strategy (0x006CCAB0, which also writes the byte when it differs).
    Join(u8),
    /// Write this clan byte only (0x006F834F: the pet and the npc/unit-set arms write 0).
    Byte(u8),
    /// Nothing: no clan, the byte stands as it is.
    Leave,
}

/// The jobs in which a figure counts as idle (0x006E3A90).
pub(crate) fn idle_job(id: JobId) -> bool {
    matches!(id.0, 1 | 42 | 106 | 140)
}

impl World {
    /// Turn the strategy AI on.
    pub fn enable_creature_ai(&mut self) {
        self.ai.enabled = true;
    }

    /// The clan a figure counts in for the AI's enemy tests: an owned figure is in its player's
    /// clan (28 + the player's `+0x14E` byte, 0 for the campaign player; the auto clan
    /// 0x006CD2B0 writes that byte on an owned figure), whatever its record holds (draft: the
    /// RTS production path does not write the byte), else its clan byte.
    pub(crate) fn clan_byte(&self, f: &Figure) -> u8 {
        if f.owner != 0 {
            PLAYER_CLAN.wrapping_add(self.player_clan_byte(f.owner))
        } else {
            f.clan
        }
    }

    /// The engine's auto clan (0x006CD2B0) for a figure with no clan of its own choosing
    /// (AI-01-03): an owned figure takes clan `28 + the player's +0x14E byte` (byte only); a
    /// pet (kind 12), a figure with an npc id, or one whose unit is in GameData's `+0x48` set
    /// (ours: flag bit 24) takes byte 0 and no strategy; with figure flag 0x10000 only factions
    /// 4 and 0x12 join clan 0; faction 4 (animals) joins clan 0; every other figure joins the
    /// clan of its race byte (`+0x1A`, searched downwards from the clan count, 0x006CCCA0) or
    /// the lowest free clan 1..=27 made for it (0x006CDD70), and clan 0 when none is free.
    fn auto_clan(
        &self,
        f: &Figure,
        clan_race: impl Fn(u8) -> Option<u8>,
        clan_taken: impl Fn(u8) -> bool,
    ) -> ClanAssign {
        if f.owner != 0 {
            return ClanAssign::Byte(self.clan_byte(f));
        }
        if f.job.task == crate::figure::KIND_PET {
            return ClanAssign::Byte(0);
        }
        if f.npc_id != 0 || f.flags & NO_AUTO_CLAN != 0 {
            return ClanAssign::Byte(0);
        }
        let faction = self
            .battle
            .as_ref()
            .and_then(|r| r.race(f.race))
            .map_or(0, |r| r.faction);
        if f.flags & CLAN_ZERO_ONLY != 0 {
            return if faction == ANIMAL_FACTION || faction == CLAN_ZERO_FACTION_ALT {
                ClanAssign::Join(0)
            } else {
                ClanAssign::Leave
            };
        }
        if faction == ANIMAL_FACTION {
            return ClanAssign::Join(0);
        }
        if let Some(clan) = (1..=MAX_AI_CLAN)
            .rev()
            .find(|c| clan_race(*c) == Some(f.race))
        {
            return ClanAssign::Join(clan);
        }
        match (1..=MAX_AI_CLAN).find(|c| !clan_taken(*c)) {
            Some(clan) => ClanAssign::Join(clan),
            None => ClanAssign::Join(0),
        }
    }

    /// Give a freshly spawned figure the clan the engine's `SetClan` would for it (0x006CCB20,
    /// AI-01-03), so its strategy AI runs like a map placement's: the auto clan's answer
    /// ([`World::auto_clan`]) written to its clan byte. Writes and returns the clan, or `None`
    /// for a figure the world does not hold. The dev menu calls it after
    /// [`World::spawn_figure`]; a map's clan byte and a script spawn's clan argument do the
    /// same there.
    pub fn assign_ai_clan(&mut self, index: u16) -> Option<u8> {
        let f = self.figure(index)?.clone();
        let clan = match self.auto_clan(
            &f,
            |c| self.ai.clans.get(&c).map(|clan| clan.race),
            |c| self.ai.clans.contains_key(&c) || self.ai.vacant.contains_key(&c),
        ) {
            ClanAssign::Join(c) | ClanAssign::Byte(c) => {
                self.figure_mut(index)?.clan = c;
                c
            }
            ClanAssign::Leave => f.clan,
        };
        Some(clan)
    }

    /// Give the AI the platform's `Ai.lua` tables. Clans made from now on read them; the goals a
    /// save brought read their parameters again, as the engine's load does (SAVE-01-T7).
    pub fn set_ai_script(&mut self, script: AiScript) {
        self.ai.script = script;
        self.reread_ai_script();
    }

    /// Whether the strategy pass falls on `tick`.
    pub fn is_ai_tick_for(tick: u64, period: u64) -> bool {
        tick > 1 && tick % period.max(1) == 1
    }

    /// The strategy pass (stage 1 of the tick).
    pub fn creature_pass(&mut self) {
        if !self.ai.enabled || self.battle.is_none() {
            return;
        }
        if self.ai.rebuild_pending {
            self.ai.rebuild_pending = false;
            self.rejoin_after_load();
        }
        if self.ai.first_trigger {
            self.ai.vacant.retain(|_, race| *race != 0);
            self.ai.first_trigger = false;
        }
        if !Self::is_ai_tick_for(self.tick, self.rules.ai_period) {
            return;
        }
        self.ai_sync_members();
        let ids: Vec<u8> = self.ai.clans.keys().copied().collect();
        for id in ids {
            let Some(mut clan) = self.ai.clans.remove(&id) else {
                continue;
            };
            if clan.race != 0 {
                self.clan_turn(id, &mut clan);
            }
            self.ai.clans.insert(id, clan);
        }
        self.ai.attack_wave = None;
    }

    /// The clan a figure belongs to under the engine's rule (AI-01-03), from its clan byte.
    /// `pending` carries the clans this sync pass has already decided to make (id -> the race
    /// of their first member), so a later figure's race arm sees them as the engine's
    /// sequential creation does.
    fn ai_clan_of(&self, f: &Figure, pending: &BTreeMap<u8, u8>) -> Option<u8> {
        // A tower's shooter is the building's: no clan takes it (the rebuild after a load skips
        // flag 0x20000, 0x00677AD0), so no goal, wave or retreat ever orders it.
        if !valid(f) || f.is_immobile() || f.owner != 0 || f.npc_id != 0 {
            return None;
        }
        if (1..=MAX_AI_CLAN).contains(&f.clan) {
            return Some(f.clan);
        }
        // No clan byte of its own (0, or 0xFF which `SetClan` also sends to the auto clan):
        // the auto clan decides (0x006CD2B0). A byte of 100 or above 27 stands for no clan, as
        // before. The byte-only and leave arms join no strategy.
        if f.clan != 0 && f.clan != 0xFF {
            return None;
        }
        match self.auto_clan(
            f,
            |c| {
                pending
                    .get(&c)
                    .copied()
                    .or_else(|| self.ai.clans.get(&c).map(|clan| clan.race))
            },
            |c| {
                pending.contains_key(&c)
                    || self.ai.clans.contains_key(&c)
                    || self.ai.vacant.contains_key(&c)
            },
        ) {
            ClanAssign::Join(c) => Some(c),
            ClanAssign::Byte(_) | ClanAssign::Leave => None,
        }
    }

    /// Bring the clans' member sets up to the figure table: a figure joins when it first shows
    /// (the engine joins it when it is created), and leaves when it is gone or changed sides.
    fn ai_sync_members(&mut self) {
        let mut joins: Vec<(u16, u8, u8)> = Vec::new();
        let mut leaves: Vec<(u16, u8)> = Vec::new();
        // A freed slot that is used again holds a new figure.
        let freed: Vec<u16> = self
            .ai
            .settled
            .iter()
            .copied()
            .filter(|&i| self.figure(i).is_none_or(|f| f.is_free()))
            .collect();
        for i in freed {
            self.ai.settled.remove(&i);
        }
        // The clans this pass will have made, with their first member's race: the race arm
        // reads them (and the lowest-free search skips them) in figure order.
        let mut pending: BTreeMap<u8, u8> = BTreeMap::new();
        for (i, f) in self.figures() {
            let now = self
                .ai_clan_of(f, &pending)
                .filter(|_| !self.ai.settled.contains(&i) || self.ai.member_of.contains_key(&i));
            match (self.ai.member_of.get(&i).copied(), now) {
                (Some(c), Some(n)) if c == n => {}
                (Some(c), n) => {
                    // Freed, dead and reserved figures leave in the clan's own turn.
                    if !valid(f) {
                        continue;
                    }
                    leaves.push((i, c));
                    if let Some(n) = n.filter(|_| !self.ai.settled.contains(&i)) {
                        pending.entry(n).or_insert(f.race);
                        joins.push((i, n, f.race));
                    }
                }
                (None, Some(n)) => {
                    pending.entry(n).or_insert(f.race);
                    joins.push((i, n, f.race));
                }
                (None, None) => {}
            }
        }
        for (i, c) in leaves {
            self.ai_leave(i, c);
        }
        for (i, c, race) in joins {
            self.ai_join(i, c, race);
        }
    }

    /// Every clan's strategy ends and its entry stays, vacant and without a race (0x006CCE60, run
    /// when the last player leaves the map, CAMPAIGN-01-24). When the map is entered again the
    /// figures go back into their clans by their clan byte and each clan starts over from
    /// `Ai.lua` (0x006CD720 -> 0x006CCB20), so the byte is written here for a member that has none
    /// of its own (the engine writes it as a figure joins, 0x006CCAB0).
    ///
    /// Clan 0 keeps its strategy (ours): the engine's dump holds no clan 0 at all, so its animals
    /// stand still on every map that is loaded again, which this crate's saves avoid (SAVE-01-T7).
    pub(crate) fn stop_strategies(&mut self) {
        let members: Vec<(u16, u8)> = self
            .ai
            .member_of
            .iter()
            .filter(|(_, clan)| **clan != 0)
            .map(|(index, clan)| (*index, *clan))
            .collect();
        for (index, clan) in members {
            self.ai.member_of.remove(&index);
            if let Some(f) = self.figure_mut(index) {
                f.clan = clan;
            }
        }
        let ids: Vec<u8> = self.ai.clans.keys().copied().filter(|c| *c != 0).collect();
        for id in ids {
            self.ai.clans.remove(&id);
            self.ai.vacant.insert(id, 0);
        }
        self.ai.vacant.values_mut().for_each(|race| *race = 0);
        self.ai.rebuild_pending = true;
        self.ai.first_trigger = true;
    }

    fn ai_leave(&mut self, index: u16, clan: u8) {
        self.ai.member_of.remove(&index);
        if let Some(c) = self.ai.clans.get_mut(&clan) {
            c.members.remove(&index);
            for g in c.goal.groups.values_mut() {
                g.members.remove(&index);
            }
        }
    }

    /// A figure joins `clan` (0x006CCEE0): the strategy is made with its race when the clan has
    /// none yet, then the figure enters the goal's pool.
    pub(crate) fn ai_join(&mut self, index: u16, clan: u8, race: u8) {
        if !self.ai.clans.contains_key(&clan) {
            self.ai.vacant.remove(&clan);
            let race = if clan == 0 { ANY_RACE } else { race };
            let kind = self.ai_goal_kind(clan, race);
            let mut c = Clan {
                race,
                members: BTreeSet::new(),
                home: HomePoint::default(),
                enemy: 0,
                goal: goals::empty_goal(GoalKind::Default),
            };
            c.goal = self.make_goal(clan, &mut c, kind);
            self.ai.clans.insert(clan, c);
        }
        let Some(mut c) = self.ai.clans.remove(&clan) else {
            return;
        };
        if c.members.insert(index) {
            self.ai.member_of.insert(index, clan);
            let pool = c.goal.pool;
            self.group_insert(&mut c.goal, pool, index);
        }
        self.ai.clans.insert(clan, c);
    }

    /// The goal `Ai.lua` names for the clan, else the race default (0x00768810, 0x00768AF0).
    fn ai_goal_kind(&self, clan: u8, race: u8) -> GoalKind {
        let named = self
            .ai
            .script
            .clan(clan)
            .map_or(0, |t| script::int(t, "Goal"));
        if named != 0 {
            if let Some(kind) = u32::try_from(named).ok().and_then(GoalKind::from_number) {
                return kind;
            }
        }
        let flags = if race == ANY_RACE {
            None
        } else {
            Some(
                self.battle
                    .as_ref()
                    .and_then(|r| r.race(race))
                    .map_or(0, |r| r.ai_flags),
            )
        };
        GoalKind::of_race_flags(flags)
    }

    /// A script changes a clan's goal (`AiChangeGoal`, 0x006CE510; clans 0..=27). The members
    /// lose their activity and start over in the new goal's pool.
    pub fn ai_change_goal(&mut self, clan: u8, goal: u32) {
        if clan > MAX_AI_CLAN {
            return;
        }
        let Some(kind) = GoalKind::from_number(goal) else {
            return;
        };
        let Some(mut c) = self.ai.clans.remove(&clan) else {
            return;
        };
        for &m in &c.members {
            if let Some(f) = self.figure_mut(m) {
                f.activity = 0;
            }
        }
        c.home = HomePoint::default();
        c.enemy = 0;
        c.goal = self.make_goal(clan, &mut c, kind);
        let members: Vec<u16> = c.members.iter().copied().collect();
        let pool = c.goal.pool;
        for m in members {
            if self.figure(m).is_some_and(valid) {
                self.group_insert(&mut c.goal, pool, m);
            }
        }
        self.ai.clans.insert(clan, c);
    }

    /// `AttackWave` (0xFE2): kept for one pass; no reader in the AI was found (AI-01-15).
    pub fn ai_attack_wave(&mut self, source_race: u32, target_race: u32, percent: u32) {
        if source_race < 0xDF && target_race < 0xDF && percent <= 100 {
            self.ai.attack_wave = Some((source_race as u8, target_race as u8, percent as u8));
        }
    }

    /// `ClanAttack` (0xFE6, 0x006CE560): queued on a clan whose goal is Script; ignored
    /// otherwise, as in the engine.
    pub fn ai_clan_attack(&mut self, number: u16, clan: u8, target: Cell, run: bool) -> bool {
        let size = self.grid.size();
        if clan > MAX_AI_CLAN || target.x > size || target.y > size {
            return false;
        }
        match self.ai.clans.get_mut(&clan).map(|c| &mut c.goal.detail) {
            Some(goals::GoalDetail::Script(s)) => {
                s.queue.push(ClanAttackRequest {
                    number,
                    target,
                    run,
                });
                s.pending = true;
                true
            }
            _ => false,
        }
    }

    /// One clan's turn (0x00768CC0): drop members that are gone, then the goal's trigger.
    fn clan_turn(&mut self, id: u8, clan: &mut Clan) {
        let gone: Vec<u16> = clan
            .members
            .iter()
            .copied()
            .filter(|&m| !self.figure(m).is_some_and(valid))
            .collect();
        for m in gone {
            clan.members.remove(&m);
            self.ai.member_of.remove(&m);
        }
        let no_scout = match &clan.goal.detail {
            goals::GoalDetail::Agressive(a) => a.no_scout.clone(),
            _ => Vec::new(),
        };
        let view = ClanView {
            id,
            home: clan.home,
            enemy: clan.enemy,
            no_scout,
        };
        self.goal_trigger(&view, clan);
    }

    // ---- the clan alarm (AI-01-16) ----

    /// What the sight pass adds for the strategy AI (0x007635D3's hostile-pair branch): clan mates
    /// within the looker's hearing range pass an alarm on, both figures of a hostile pair that see
    /// each other get AI bit 0x20, and two battle-AI slots run on the pair.
    ///
    /// - **Slot 3** (0x006CB27C), every hostile pair: the seen figure's seen-by-clan mask at
    ///   `+0x201` gets `1 << (clan & 0x1f)` (0x006CB300 ORs it in, 0x006CAE00 tests it, so a
    ///   figure is marked **once** per clan) and the looker's action-target byte at `+0x1A6` is
    ///   cleared. The engine also logs the seen figure's cell (`Eng_Ai_KnownEnemiesClan`); it
    ///   records nothing for the clan - the KB's "known enemies clan and cell" was a misreading
    ///   (AI-PLAN round 23 §5).
    /// - **Slot 5** (`TestAlarmed` 0x006CB474), for every hostile pair whose looker has no entity
    ///   clan: an unowned looker of a clan 1..=27 whose strategy entry names an enemy clan is
    ///   alarmed (AI bit 1) by a seen figure of that clan, and the body's tail clears the looker's
    ///   target byte as well. The engine gates the slot on the looker having **no entity clan**
    ///   (0x006CAE30 reads record +0x1C, so an owned figure never reaches it), not on a formation.
    ///   Its event `0x18` broadcast (0x006C3780: {0x18, world word, clan word, figure id, cell} to
    ///   the registered listeners, for an enemy clan above 27 and activity 4 or 7) is left out: no
    ///   receiver of the broadcast is read (AI-01-16).
    ///
    /// Ours reads [`clan_byte`] for both the mask and the enemy match, where the engine reads the
    /// record's clan byte (0x00678FA0): an owned figure counts in its player's clan, the same rule
    /// the give-up's gate uses (the deviation AI-01-16 records for the mask and the match).
    pub(crate) fn sight_alarm(&mut self, index: u16, vis: u32, hear: u32, seen: &[u16]) {
        let Some(me) = self.figure(index).cloned() else {
            return;
        };
        if me.owner == 0 && (1..=MAX_AI_CLAN).contains(&me.clan) {
            let friends: Vec<u16> = self
                .figures()
                .filter(|(o, t)| {
                    *o != index
                        && valid(t)
                        && t.clan == me.clan
                        && t.owner == 0
                        && crate::path::heuristic(me.cell, t.cell) <= vis.min(hear)
                })
                .filter(|(_, t)| {
                    self.battle
                        .as_ref()
                        .is_some_and(|r| r.relation(me.race, t.race) > 0)
                })
                .map(|(o, _)| o)
                .collect();
            for o in friends {
                let either = self
                    .figure(index)
                    .is_some_and(|f| f.ai_flags & ai_flags::ALARMED != 0)
                    || self
                        .figure(o)
                        .is_some_and(|f| f.ai_flags & ai_flags::ALARMED != 0);
                if either {
                    for f in [index, o] {
                        if let Some(f) = self.figure_mut(f) {
                            f.ai_flags |= ai_flags::ALARMED;
                        }
                    }
                }
            }
        }
        let enemy = if me.owner == 0 {
            self.ai.clans.get(&me.clan).map_or(0, |c| c.enemy)
        } else {
            0
        };
        // The clan the mask marks (slot 3) and whether slot 5 has a clan entry to read.
        let mask_clan = self.clan_byte(&me) & 0x1f;
        let clanned = me.owner == 0 && (1..=MAX_AI_CLAN).contains(&me.clan) && enemy != 0;
        for &o in seen {
            // Slot 3: the seen figure is marked once per clan; the looker's target byte is
            // cleared after the mark attempt, whether or not the bit was already there.
            if let Some(t) = self.figure_mut(o) {
                t.seen_by_clans |= 1u32 << mask_clan;
            }
            self.clear_action_target(index);
            // Slot 5: a figure of the clan's named enemy clan alarms the looker; the body ends
            // clearing the looker's target byte.
            let their = self.figure(o).map_or(0, |t| self.clan_byte(t));
            if clanned {
                if their == enemy {
                    if let Some(f) = self.figure_mut(index) {
                        f.ai_flags |= ai_flags::ALARMED;
                    }
                }
                self.clear_action_target(index);
            }
            for f in [index, o] {
                if let Some(f) = self.figure_mut(f) {
                    f.ai_flags |= ai_flags::SEEN;
                }
            }
        }
    }
    // ---- groups (AI-01-05) ----

    /// The figure joins group `id` (0x0076C1A0 / 0x00779170). False when the group is full.
    pub(crate) fn group_insert(&mut self, goal: &mut Goal, id: u8, index: u16) -> bool {
        goal.joins = goal.joins.wrapping_add(1);
        let Some(g) = goal.groups.get_mut(&id) else {
            return false;
        };
        if g.kind != 0 && g.size != 0 && g.members.len() > usize::from(g.size) {
            return false;
        }
        g.members.insert(index);
        let activity = g.activity.id();
        let Some((unit, cell, speed)) = self
            .figure(index)
            .map(|f| (f.unit_id, f.cell, f.stats.walk_speed().max()))
        else {
            return true;
        };
        if unit != 0 && g.leader == 0 {
            g.leader = index;
            g.leader_cell = cell;
            g.leader_speed = speed;
        }
        let leader = g.leader;
        let leader_valid = leader != 0 && self.figure(leader).is_some_and(valid);
        if let Some(f) = self.figure_mut(index) {
            f.activity = activity;
            if leader_valid {
                f.group_leader = leader;
            }
        }
        true
    }

    /// Move a member from one group to another (0x0076D870): it loses its master.
    pub(crate) fn group_move(&mut self, goal: &mut Goal, index: u16, from: u8, to: u8) -> bool {
        if !self.figure(index).is_some_and(valid) {
            return false;
        }
        if !self.group_insert(goal, to, index) {
            return false;
        }
        if let Some(g) = goal.groups.get_mut(&from) {
            g.members.remove(&index);
        }
        self.unfollow(index);
        true
    }

    /// End a follow (0x006B6D10 with no master).
    pub(crate) fn unfollow(&mut self, index: u16) {
        if let Some(f) = self.figure_mut(index) {
            f.master = 0;
            f.flags &= !figure_flags::FOLLOW;
        }
    }

    /// Make a group (0x0076D0F0): the lowest free id other than the pool's.
    pub(crate) fn make_group(
        &mut self,
        goal: &mut Goal,
        kind: u8,
        size: u8,
        activity: Activity,
    ) -> u8 {
        let id = (0..=u8::MAX)
            .find(|i| *i != goal.pool && !goal.groups.contains_key(i))
            .unwrap_or(u8::MAX);
        let mut g = Group::new(kind, size, activity);
        g.status = status::NEW;
        goal.groups.insert(id, g);
        id
    }

    /// Fill group `id` with the lowest-id pool members until it holds `size` (0x0076D530).
    pub(crate) fn fill_lowest(&mut self, goal: &mut Goal, id: u8, size: u8) {
        loop {
            let pool = goal.pool;
            let Some(&first) = goal.groups.get(&pool).and_then(|g| g.members.iter().next()) else {
                return;
            };
            if goal
                .groups
                .get(&id)
                .is_none_or(|g| g.members.len() >= usize::from(size))
            {
                return;
            }
            if !self.group_move(goal, first, pool, id) {
                // A member that cannot move (gone) leaves the pool so the loop ends.
                if let Some(p) = goal.groups.get_mut(&pool) {
                    p.members.remove(&first);
                }
            }
        }
    }

    /// Give every member back to the pool and drop the group (0x0076C9C0).
    pub(crate) fn dissolve(&mut self, goal: &mut Goal, id: u8) {
        if id == goal.pool {
            return;
        }
        let members: Vec<u16> = goal
            .groups
            .get(&id)
            .map(|g| g.members.iter().copied().collect())
            .unwrap_or_default();
        let pool = goal.pool;
        for m in members {
            if self.figure(m).is_some_and(valid) && self.group_move(goal, m, id, pool) {
                if let Some(f) = self.figure_mut(m) {
                    f.ai_flags &= !ai_flags::SCOUT;
                }
            }
        }
        goal.groups.remove(&id);
    }

    /// Set the activity of a group and of its members' activity bytes (0x00779C90).
    pub(crate) fn set_group_activity(&mut self, goal: &mut Goal, id: u8, activity: Activity) {
        let Some(g) = goal.groups.get_mut(&id) else {
            return;
        };
        let a = activity.id();
        g.activity = activity;
        let members: Vec<u16> = g.members.iter().copied().collect();
        for m in members {
            if let Some(f) = self.figure_mut(m) {
                f.activity = a;
            }
        }
    }

    /// The goal's trigger (0x0076DC80; the Script goal has its own, AI-01-13).
    fn goal_trigger(&mut self, view: &ClanView, clan: &mut Clan) {
        if clan.goal.kind == GoalKind::Script {
            self.script_trigger(view, clan);
            return;
        }
        if clan.goal.kind == GoalKind::None {
            return;
        }
        if !clan.goal.initialized {
            self.goal_init(view, &mut clan.goal);
            clan.goal.initialized = true;
        }
        self.goal_decision(view, clan);
        let ids: Vec<u8> = clan.goal.groups.keys().copied().collect();
        for id in ids {
            let s = self.group_trigger(view, &mut clan.goal, id);
            if let Some(g) = clan.goal.groups.get_mut(&id) {
                g.status = s;
            }
        }
        let count = clan.goal.groups.len();
        for id in 0..=count {
            let Ok(id) = u8::try_from(id) else {
                break;
            };
            if id == clan.goal.pool {
                continue;
            }
            let Some(g) = clan.goal.groups.get_mut(&id) else {
                continue;
            };
            if g.status == status::DONE {
                self.dissolve(&mut clan.goal, id);
            } else {
                g.status = g.size_status();
            }
        }
    }

    /// One group's turn (0x0077A000): the leader, then the activity for each member.
    pub(crate) fn group_trigger(&mut self, view: &ClanView, goal: &mut Goal, id: u8) -> u8 {
        let Some(g) = goal.groups.get(&id) else {
            return status::DONE;
        };
        if g.members.is_empty() {
            return status::DONE;
        }
        let leader = g.leader;
        let leader_ok = leader != 0
            && self
                .figure(leader)
                .is_some_and(|f| valid(f) && f.owner == 0)
            && g.members.contains(&leader);
        let mut new_leader = false;
        if !leader_ok {
            self.choose_leader(goal, id);
            new_leader = true;
        }
        let members: Vec<u16> = goal
            .groups
            .get(&id)
            .map(|g| g.members.iter().copied().collect())
            .unwrap_or_default();
        for m in members {
            if !self.figure(m).is_some_and(valid) {
                if let Some(g) = goal.groups.get_mut(&id) {
                    g.members.remove(&m);
                }
                continue;
            }
            let leader = goal.groups.get(&id).map_or(0, |g| g.leader);
            if new_leader {
                if let Some(f) = self.figure_mut(m) {
                    f.group_leader = leader;
                }
            }
            let result = self.run_activity(view, goal, id, m);
            let (alarmed, own_leader) = self.figure(m).map_or((false, 0), |f| {
                (f.ai_flags & ai_flags::ALARMED != 0, f.group_leader)
            });
            if alarmed {
                if let Some(l) = self.figure_mut(own_leader) {
                    l.ai_flags |= ai_flags::ALARMED;
                }
                if let Some(g) = goal.groups.get_mut(&id) {
                    g.alarmed = true;
                }
            }
            if let Some(g) = goal.groups.get_mut(&id) {
                if m == g.leader {
                    g.result = result;
                }
            }
        }
        match goal.groups.get(&id) {
            Some(g) if !g.members.is_empty() => g.result,
            _ => status::DONE,
        }
    }

    /// A group's first trigger (0x007797B0): as [`World::group_trigger`], but every member runs
    /// the activity's first trigger (slot 4) instead of its run. The answer is the leader's.
    pub(crate) fn group_setup(&mut self, _view: &ClanView, goal: &mut Goal, id: u8) -> u8 {
        let Some(g) = goal.groups.get(&id) else {
            return status::DONE;
        };
        if g.members.is_empty() {
            return status::DONE;
        }
        let leader = g.leader;
        let leader_ok = leader != 0
            && self
                .figure(leader)
                .is_some_and(|f| valid(f) && f.owner == 0)
            && g.members.contains(&leader);
        let mut new_leader = false;
        if !leader_ok {
            self.choose_leader(goal, id);
            new_leader = true;
        }
        let members: Vec<u16> = goal
            .groups
            .get(&id)
            .map(|g| g.members.iter().copied().collect())
            .unwrap_or_default();
        for m in members {
            if !self.figure(m).is_some_and(valid) {
                if let Some(g) = goal.groups.get_mut(&id) {
                    g.members.remove(&m);
                }
                continue;
            }
            let leader = goal.groups.get(&id).map_or(0, |g| g.leader);
            if new_leader {
                if let Some(f) = self.figure_mut(m) {
                    f.group_leader = leader;
                }
            }
            let result = self.setup_activity(goal, id, m);
            let (alarmed, own_leader) = self.figure(m).map_or((false, 0), |f| {
                (f.ai_flags & ai_flags::ALARMED != 0, f.group_leader)
            });
            if alarmed {
                if let Some(l) = self.figure_mut(own_leader) {
                    l.ai_flags |= ai_flags::ALARMED;
                }
                if let Some(g) = goal.groups.get_mut(&id) {
                    g.alarmed = true;
                }
            }
            if let Some(g) = goal.groups.get_mut(&id) {
                if m == g.leader {
                    g.result = result;
                }
            }
        }
        match goal.groups.get(&id) {
            Some(g) if !g.members.is_empty() => g.result,
            _ => status::DONE,
        }
    }

    /// Put a figure onto `to` at once (0x00702CD6): it leaves its cell and stands on the new
    /// one; its job goes on.
    pub(crate) fn ai_place(&mut self, index: u16, to: Cell) {
        if to.x >= self.grid.size() || to.y >= self.grid.size() {
            return;
        }
        if self.figure(index).is_some_and(Figure::is_immobile) {
            return;
        }
        self.clear_route(index);
        if let Some(f) = self.figure_mut(index) {
            f.cell = to;
            f.path_code = crate::direction::PathCode::default();
        }
    }

    /// A new leader: the first valid member (0x00779D90).
    fn choose_leader(&mut self, goal: &mut Goal, id: u8) {
        let Some(g) = goal.groups.get(&id) else {
            return;
        };
        let pick = g
            .members
            .iter()
            .copied()
            .find(|&m| self.figure(m).is_some_and(valid));
        let Some(m) = pick else {
            return;
        };
        let Some((cell, speed)) = self.figure(m).map(|f| (f.cell, f.stats.walk_speed().max()))
        else {
            return;
        };
        if let Some(g) = goal.groups.get_mut(&id) {
            g.leader = m;
            g.leader_cell = cell;
            g.leader_speed = speed;
        }
        self.unfollow(m);
    }

    // ---- orders (AI-01-08) ----

    /// The AI's walk order (0x006FBBFB): validated (0x006F9346), then job 38 with the given
    /// walking mode and run flag. The base point is cleared.
    pub(crate) fn ai_order_walk(
        &mut self,
        index: u16,
        to: Cell,
        walking_mode: u8,
        run: bool,
    ) -> bool {
        let size = self.grid.size();
        let Some(f) = self.figure(index) else {
            return false;
        };
        if !valid(f) || f.is_immobile() || to.x >= size || to.y >= size || to == f.cell {
            return false;
        }
        if self.grid.sector(f.cell) != self.grid.sector(to) {
            return false;
        }
        self.ai_order_setup(index);
        if let Some(f) = self.figure_mut(index) {
            f.next_job = JobRecord {
                id: JobId::GOTO,
                flags: job_flags::MANUAL_JOB_CHANGE | if run { job_flags::RUN_MODE } else { 0 },
                walking_mode,
                walk_to: (to.x, to.y),
                ..JobRecord::default()
            };
        }
        true
    }

    /// What every AI order does to the figure first (0x006FA3CE).
    fn ai_order_setup(&mut self, index: u16) {
        if let Some(f) = self.figure_mut(index) {
            f.ai_flags &= !ai_flags::ORDER_CLEARS;
            if f.flags & figure_flags::FOLLOW != 0 {
                f.master = 0;
                f.flags &= !figure_flags::FOLLOW;
            }
            f.destination = Cell::default();
        }
    }

    /// Follow the leader (0x006FBBA0 with the follow flag).
    pub(crate) fn ai_follow(&mut self, index: u16, leader: u16) {
        if index == leader || !self.figure(leader).is_some_and(valid) {
            return;
        }
        if !self
            .figure(index)
            .is_some_and(|f| valid(f) && !f.is_immobile())
        {
            return;
        }
        self.ai_order_setup(index);
        if let Some(f) = self.figure_mut(index) {
            f.master = leader;
            f.flags |= figure_flags::FOLLOW;
        }
    }

    /// Stop where it stands (0x006FD571). The engine writes job 3, which has no handler and
    /// falls back to idle (T-001: an alarmed scout shows job 42 the tick it stops).
    pub(crate) fn ai_stop(&mut self, index: u16) {
        let Some(f) = self.figure(index) else {
            return;
        };
        if !valid(f) {
            return;
        }
        self.ai_order_setup(index);
        if let Some(f) = self.figure_mut(index) {
            f.next_job = JobRecord {
                id: JobId::WARRIOR_NOTHING,
                flags: job_flags::MANUAL_JOB_CHANGE,
                ..JobRecord::default()
            };
        }
    }

    /// The nearest standing place to `centre` within rings `lo..=hi` for figure `index`
    /// (0x0074EAE0): the engine's offset table in its order; `strict` refuses any cell a figure
    /// stands on.
    pub(crate) fn ai_nudge(
        &self,
        index: u16,
        centre: Cell,
        lo: u16,
        hi: u16,
        strict: bool,
    ) -> Option<Cell> {
        let me = self.figure(index)?;
        let own = me.cell;
        // The cell flag 0x10 marks the figure's own cell too: a strict search never returns it,
        // a lenient one only when the figure itself is not standing still (0x006E3800).
        let self_still = crate::world::STATIONARY_JOBS.contains(&me.job.id.0);
        let sector = self.grid.sector(own);
        let occupants: BTreeMap<Cell, Occupant> = self.occupants(index);
        let size = i32::from(self.grid.size());
        let first = match lo {
            0 => 0,
            1 => 1,
            r => 4 * usize::from(r) * (usize::from(r) + 1),
        };
        let last = 4 * usize::from(hi) * (usize::from(hi) + 1);
        let table = crate::spells::spiral();
        for &(dx, dy) in table.iter().take(last + 1).skip(first) {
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
            if cell == own && (strict || self_still) {
                continue;
            }
            if strict && occupants.contains_key(&cell) {
                continue;
            }
            if !strict && occupants.get(&cell) == Some(&Occupant::Stationary) {
                continue;
            }
            return Some(cell);
        }
        None
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests;

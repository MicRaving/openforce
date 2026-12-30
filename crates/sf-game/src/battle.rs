// SPDX-License-Identifier: GPL-3.0-or-later
//! The battle check: how a figure with `CHECK_BATTLE` picks an enemy and starts a fight without an
//! order (FIG-JOB-T3, FIG-JOB-01 hook, COMBAT-01-07).
//!
//! Once per pass of the figure-job loop, before a figure's handler runs, a figure whose job has the
//! `CHECK_BATTLE` flag asks the battle AI what to do. What is implemented is the part that T-001
//! confirms:
//!
//! - **Candidates** are the enemies in the figure's own hate table that are alive, attackable,
//!   hostile by the faction matrix (GameData chunk 2023, through the race's faction in chunk 2022)
//!   or by owner, within 35 cells, and have hate above zero; for a player's ordinary unit with none
//!   of these, the hostiles it sees within its vision range.
//! - **The pick** is the cheapest action of all, weapons and spells in one comparison with the
//!   score's random factor (`battle_score.rs`, AI-01-17). The blow's reach is the melee weapon
//!   block's own band ([`blow_reach`]).
//! - **The start** is job 40 when the pick is within weapon reach; otherwise a monster hunts it
//!   (job 39) and a player's figure stays where it is (it never chases on its own).
//! - **The cycle end** of job 40 re-picks (FIG-JOB-56): a target back inside the blow's band is
//!   blown, one outside it is chased again while the figure may move and the target stands inside
//!   the 40-cell leash, and only beyond the leash (or without the may-move word) does the
//!   stand-down run. A chase that cannot walk any further ends the job and the figure idles; the
//!   next check picks afresh.
//!
//! Left out, and named in the spec: the delay before a monster reacts.

use std::collections::BTreeMap;

use sf_data::Database;

use crate::battle_score::{Action, BattleList, Best};
use crate::figure::{figure_flags, Cell, Figure};
use crate::figure_index::CandidateSource;
use crate::handlers::{begin_pre_cast, distance_squared, MELEE_ACTION};
use crate::job::{job_flags, JobId};
use crate::path::heuristic;
use crate::ranged::AIM;

/// What the avatar and the heroes start on their own (OURS - owner 2026-11-15, docs/PARITY.md
/// "Auto-attack"). 0 = off, 1 = attack only, 2 = attack and cast. Off does **not** switch the idle
/// battle check off (owner 2026-11-24, AUTO-DEF): the figure keeps the engine's stand-ground, it
/// fights where it stands and answers an enemy in its own blow's reach, and never walks at one
/// (COMBAT-01-33, T-001); modes 1 and 2 add our chase (`World::avatar_chase`), 2 the spell AI.
/// The defaults: the avatar's is 0 (owner 2026-11-21, O3-1: it stands, the engine's behaviour for
/// fire from out of reach, 0x0075BB20; mode 1 is the old default that answers a fight it is in,
/// T-001, and never casts by itself - the battle AI's action choice 0x0075C5C1 skips it); a hero
/// attacks on sight and casts from its spell AI (0x0075C5C1, `ai_spell_choice`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoAttack {
    pub avatar: u8,
    pub hero: u8,
}

impl AutoAttack {
    /// The modes clamped to 0..=2.
    pub fn new(avatar: u8, hero: u8) -> AutoAttack {
        AutoAttack {
            avatar: avatar.min(2),
            hero: hero.min(2),
        }
    }
}

impl Default for AutoAttack {
    fn default() -> Self {
        // The avatar stands as the engine's does (owner 2026-11-21, O3-1); the app's setting default
        // is the same, so a loaded world and a live one agree before the settings are applied.
        AutoAttack { avatar: 0, hero: 2 }
    }
}

impl World {
    /// The auto-attack mode that governs figure `f`: the avatar's, a hero's, else none.
    pub(crate) fn auto_mode(&self, f: &Figure) -> Option<u8> {
        if f.job.task == crate::figure::KIND_AVATAR || crate::experience::is_avatar(f) {
            Some(self.auto_attack.avatar)
        } else if f.job.task == crate::heroes::KIND_HERO {
            Some(self.auto_attack.hero)
        } else {
            None
        }
    }

    /// Whether the avatar's own setting sends `index` after `target` (ours, owner 2026-11-20;
    /// PARITY "Auto-attack"). This is **one** rule read by both ends of a fight - the idle check's
    /// start ([`World::auto_battle_check`]) and job 40's cycle-end re-pick
    /// ([`World::repick_at_cycle_end`]) - because a fight that began with the chase spends its
    /// later cycles in the second one: an arm granted only in the idle check would chase once and
    /// then stand down (the owner's "autoattack seems to lack chasing again", 2026-12-02).
    ///
    /// The terms:
    /// - the figure is the avatar (`bMainChar`, kind 10) and takes **no** player's order: a move
    ///   order or an ordered attack is the player's, not the check's;
    /// - the setting's chase is on (`World::avatar_chase`, which the app sets from
    ///   `AvatarAutoAttack` >= 1) and the avatar's mode is 1 or 2 (0 is the engine's stand-ground,
    ///   COMBAT-01-33);
    /// - the target is **hostile** to the avatar and is the one the figure is on, or it **hit** the
    ///   avatar: the hit's `set_aggro` (0x006B6670) writes the provoked value (12000) above the
    ///   engaged value (10000, the pick's own `aggro_of > engaged` test), with hate 100. A fight
    ///   the avatar started itself carries **no** hate entry for its target (a blow writes the
    ///   target's table), so the "it hit me" test alone left the avatar standing when its own
    ///   target stepped out of its blow - the regression sweep's "avatar does not chase an
    ///   autoattacked target". The fight's own target therefore counts too. An enemy merely kept in
    ///   the table is not chased, or an idle avatar would drift after every creature that passed by;
    /// - the target stands inside the chase limit, measured from the cell the avatar stood on when
    ///   the first shooter drew it out (`avatar_chase_base`), so a chain of shooters cannot lead it
    ///   across the map.
    pub(crate) fn setting_chase(&self, index: u16, target: u16) -> bool {
        let Some(me) = self.figure(index) else {
            return false;
        };
        if me.job.task != crate::figure::KIND_AVATAR || me.manual.is_some() || !self.avatar_chase {
            return false;
        }
        if !self.auto_mode(me).is_some_and(|m| m >= 1) {
            return false;
        }
        let Some(t) = self.figure(target) else {
            return false;
        };
        if !self.enemies(me, t) {
            return false;
        }
        let on_it = me.job.target.kind == 1 && me.job.target.index == target;
        let hit_by_target = me
            .hate
            .iter()
            .any(|e| e.figure == target && e.aggro > self.rules.engaged_aggro);
        if !(on_it || hit_by_target) {
            return false;
        }
        let chase_from = self.avatar_chase_base.unwrap_or(me.cell);
        heuristic(chase_from, t.cell) < self.rules.chase_limit
    }
}

use crate::spells::in_cast_range;
use crate::world::enter_job_flags;
use crate::world::World;

/// How far (squared, plus one) a hate-table entry may be and still count (0x0075E982: 35 cells).
/// The value is the `combat.candidate_radius` rule; `combat.chase_limit` is the monster's hunting
/// bound below (0x0075BB20: 40, by the engine's distance, the attacker's reach added).
/// How far around the base point the way home may end (0x006F471A: a free cell within 15).
/// The stand-down's walk-home ring bound is a per-figure draw of 0..=15 rings
/// (0x006CF130(0, 0xF) inside 0x006F471A); the traced wolves found their cell well inside it.
/// Target flag: cannot be attacked (bit 17 of the figure flags).
pub(crate) const NOT_TARGETABLE: u32 = crate::figure::figure_flags::TOWER;

/// What the battle check needs to know about a race (GameData chunk 2022).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RaceBattle {
    pub faction: u16,
    /// Vision range in cells by day and by night.
    pub vis_day: u8,
    pub vis_night: u8,
    /// Within this many cells an enemy is noticed without a line of sight (`HearRange`).
    pub hear_range: u8,
    /// The share of the vision range, in percent, within which a seen enemy engages at once
    /// (`AggressionRange`, FIG-JOB-T5; accessor 0x0066D3C0 read by 0x006FDC8F).
    pub aggro_range: u8,
    /// The share, in percent, of a friend's weight a warrior adopts for the enemies that friend
    /// fights (`AggressionAdaptation`, `0x0066D370` read by 0x0075B7CE; RACE-01-12). 0 adopts
    /// nothing (the entry keeps only what the friend's own hate gives it).
    pub aggression_adaptation: u8,
    /// Group size cap and the idle walk radius (`GroupSizeMax`, `GroupChance`; FIG-JOB-T6).
    pub group_size_max: u8,
    pub group_chance: u8,
    /// Percentage of flight (`Flee`; 0 never, 100 always when threatened).
    pub flee: u16,
    /// The goal a clan of this race follows when its `Ai.lua` names none (`AIFlags`, AI-01-04).
    pub ai_flags: u16,
    /// Retreat chances at low life (`RetreatOnDamage`, `RetreatFollow`; 0x00762726).
    pub retreat_on_damage: u16,
    pub retreat_follow: u16,
    /// `FightSpeed` of the race row: the percentage the attack cycle is stretched by (0x0066D600
    /// read in 0x006E2740; COMBAT-01-05). 0 reads as 100.
    pub fight_speed: u8,
    /// `SensitivityVSBlunt` / `SensitivityVSSlash` (chunk 2022 bytes 12/13): the percent of a
    /// blunt / slashing blow the race takes (0x00717070 through 0x0066D470; RACE-01-02).
    pub blunt: u8,
    pub slash: u8,
}

/// The data side of the battle check: factions and how they feel about each other.
#[derive(Clone, Debug, Default)]
pub struct BattleRules {
    races: BTreeMap<u8, RaceBattle>,
    relations: BTreeMap<(u16, u16), i8>,
}

impl BattleRules {
    /// Read the race rows (chunk 2022) and the faction matrix (chunk 2023).
    pub fn from_database(db: &Database) -> Self {
        let mut rules = BattleRules::default();
        if let Some(t) = db.table(2022) {
            for r in t.iter() {
                let Some(race) = r.u8("CreoID") else { continue };
                rules.races.insert(
                    race,
                    RaceBattle {
                        faction: r.u16("Faction").unwrap_or(0),
                        vis_day: r.u8("DayVisRange").unwrap_or(0),
                        vis_night: r.u8("NightVisRange").unwrap_or(0),
                        hear_range: r.u8("HearRange").unwrap_or(0),
                        aggro_range: r.u8("AggressionRange").unwrap_or(0),
                        aggression_adaptation: r.u8("AggressionAdaptation").unwrap_or(0),
                        group_size_max: r.u8("GroupSizeMax").unwrap_or(0),
                        group_chance: r.u8("GroupChance").unwrap_or(0),
                        flee: r.u16("Flee").unwrap_or(0),
                        ai_flags: r.u16("AIFlags").unwrap_or(0),
                        retreat_on_damage: r.u16("RetreatOnDamage").unwrap_or(0),
                        retreat_follow: r.u16("RetreatFollow").unwrap_or(0),
                        fight_speed: r.u8("FightSpeed").unwrap_or(0),
                        blunt: r.u8("SensitivityVSBlunt").unwrap_or(100),
                        slash: r.u8("SensitivityVSSlash").unwrap_or(100),
                    },
                );
            }
        }
        if let Some(t) = db.table(2023) {
            for r in t.iter() {
                let (Some(from), Some(to), Some(value)) = (
                    r.u8("FactionSource"),
                    r.u8("FactionTarget"),
                    r.i8("AggressionValue"),
                ) else {
                    continue;
                };
                rules
                    .relations
                    .insert((u16::from(from), u16::from(to)), value);
            }
        }
        rules
    }

    /// A rule set from explicit rows (tests, tools).
    pub fn from_rows(races: &[(u8, RaceBattle)], relations: &[((u16, u16), i8)]) -> Self {
        BattleRules {
            races: races.iter().copied().collect(),
            relations: relations.iter().copied().collect(),
        }
    }

    /// The race row, if the table has one.
    pub fn race(&self, race: u8) -> Option<RaceBattle> {
        self.races.get(&race).copied()
    }

    /// The blunt and slash sensitivities of `race` in percent (chunk 2022 bytes 12/13,
    /// 0x0066D470; RACE-01-02). `(100, 100)` — neutral — for a race with no row.
    pub fn sensitivity(&self, race: u8) -> (u8, u8) {
        self.race(race).map_or((100, 100), |r| (r.blunt, r.slash))
    }

    /// How the faction of race `from` feels about the faction of race `to`: negative is hostile
    /// (0x0066D520). Unknown races and pairs read as 0.
    pub fn relation(&self, from: u8, to: u8) -> i8 {
        let (Some(a), Some(b)) = (self.race(from), self.race(to)) else {
            return 0;
        };
        self.relations
            .get(&(a.faction, b.faction))
            .copied()
            .unwrap_or(0)
    }

    /// The race a figure's relations are read by (0x006DA2C0, 0x0069B230): its master's when its
    /// master word is set and its FOLLOW flag (0x2000000) is clear - a spell's summon, a charmed
    /// or dominated figure - else its own. `master_race` gives the race of a live figure by slot
    /// (`World::master_race`); a master that is gone leaves the figure its own race.
    pub fn relation_race(f: &Figure, master_race: impl Fn(u16) -> Option<u8>) -> u8 {
        if f.master != 0 && !f.has_flag(figure_flags::FOLLOW) {
            if let Some(race) = master_race(f.master) {
                return race;
            }
        }
        f.race
    }

    /// Whether `a` regards `b` as an enemy (`0x006FE7B9`): two player-owned figures whose
    /// players' clan bytes (`0x00678D30`) differ are enemies; otherwise - equal clan bytes, or
    /// either owner 0 - the faction matrix decides, each figure read by its relation race
    /// ([`BattleRules::relation_race`]; `master_race` looks a master's race up,
    /// `World::master_race`; `clan_of` reads a player's clan byte, `World::clan_of`). The owner
    /// numbers are not compared: same-clan figures of a hostile race pair (a Human and a Dark
    /// Elf on one team) fall to the relation and are enemies.
    pub fn hostile(
        &self,
        a: &Figure,
        b: &Figure,
        master_race: impl Fn(u16) -> Option<u8>,
        clan_of: impl Fn(u16) -> u8,
    ) -> bool {
        if a.owner != 0 && b.owner != 0 && clan_of(a.owner) != clan_of(b.owner) {
            return true;
        }
        self.relation(
            Self::relation_race(a, &master_race),
            Self::relation_race(b, &master_race),
        ) < 0
    }

    /// Vision range in cells for `light` (0 = night, 256 = full day): the day and night rows
    /// blended (0x0066D940).
    pub fn vis_range(&self, race: u8, light: u16) -> u8 {
        let Some(row) = self.race(race) else { return 0 };
        let light = u32::from(light.min(256));
        let blended =
            (u32::from(row.vis_night) * (256 - light) + u32::from(row.vis_day) * light) >> 8;
        u8::try_from(blended).unwrap_or(u8::MAX)
    }
}

/// Which of its attack actions a figure fights with (COMBAT-01-10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttackKind {
    /// The melee blow (action 10000, job 40).
    Melee,
    /// The shot with the ranged weapon (action 0x2712, job 71).
    Ranged,
}

/// What the battle check decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BattleOutcome {
    /// Nothing to fight (or no battle rules, or not a figure that checks).
    None,
    /// Strike the enemy where it stands (job 40).
    Attack(u16),
    /// Run to the enemy (job 39).
    Hunt(u16),
    /// Give up: the enemy is too far from the figure's base point; walk back to it (job 6).
    StandDown,
    /// Cast a spell (the battle AI's choice, `spells/ai.rs`) while fighting the enemy.
    Cast(u16),
    /// Fall back at low life (job 38 away from the enemies, AI-01-20).
    Retreat,
    /// The manual hit target mode carries an ordered attack or cast on (COMBAT-01-14): the figure
    /// resumes its remembered target — this is *not* the battle AI choosing a fight, so it is a
    /// distinct outcome (the trace's "start" counts only the AI's own choices).
    Continue(u16),
    /// Attack a building (RACE-01-10 bit 5: the battle check's enemy-building pass, the second
    /// scan of 0x0075C5C1). The figure starts job 141 on the building ([`World::order_attack_building`]).
    AttackBuilding(u16),
    /// Attack a claimed monument or bindstone (RTS-01-66: ours, the engine's battle check has no
    /// monument branch). The figure starts job 8 ([`World::order_attack_monument_auto`], the
    /// dispatcher's path rather than the attack command's validator).
    AttackMonument(u16),
}

/// The weapon block a figure's blow uses: the second one-handed weapon's block (record +406,
/// read into `Figure::ranged`) for the left-hand action 0x2711, else the slot-1 block (record
/// +392, `Figure::melee`). The swing reads the block of the action the blow runs as
/// (0x006E0B00's `0x006B30A0` on the current action, COMBAT-01-08/-11).
pub fn blow_block(me: &Figure) -> crate::figure::Weapon {
    if me.job.action_type == crate::figure::DUAL_WIELD_ACTION {
        me.ranged
    } else {
        me.melee
    }
}

/// Choose the hand of the blow a cycle starts with (0x006E2740's melee entry, COMBAT-01-08/-11).
///
/// A figure with the second one-handed weapon's action (0x2711, `Figure::dual_wields`) whose
/// left hand holds a weapon block and whose left-next flag (0x4000000) is set strikes with that
/// weapon this cycle (action 0x2711) and **clears** the flag; every other case strikes with the
/// slot-1 weapon (action 10000) and **sets** the flag. The engine's entry runs once per cycle,
/// so a dual wielder alternates hands blow by blow; a figure without the action, or with an
/// empty left hand, always strikes right and keeps the flag set.
pub fn choose_blow_hand(me: &mut Figure) {
    let left_armed = me.ranged.min_damage > 0 || me.ranged.max_damage > 0;
    if me.dual_wields && left_armed && me.flags & figure_flags::HIT_LEFT_HAND_NEXT != 0 {
        me.job.action_type = crate::figure::DUAL_WIELD_ACTION;
        me.flags &= !figure_flags::HIT_LEFT_HAND_NEXT;
    } else {
        me.job.action_type = MELEE_ACTION;
        me.flags |= figure_flags::HIT_LEFT_HAND_NEXT;
    }
}

/// The reach band of a figure's blow: the weapon block of the action it blows with (record +392
/// or, for the left-hand action 0x2711, +406, copied by 0x006B3050 and handed to the reach test
/// by 0x0075E0D4), each end at least 1 - the engine asserts both are non-zero and min <= max. A
/// figure without a weapon block reads 1..1 (the bare-hands block, COMBAT-01-04). This is the
/// same band the weapon tooltip shows (COMBAT-01-13), so a spear reaches the second cell and the
/// figures fight from there (owner finding 11-06).
pub fn blow_reach(me: &Figure) -> (u32, u32) {
    let block = blow_block(me);
    let min = u32::from(block.min_range).max(1);
    let max = u32::from(block.max_range).max(min);
    (min, max)
}

/// Whether a target at `d2` (squared cell distance) is inside the figure's blow reach
/// (0x0075B550 with the melee block's band).
pub fn in_blow_reach(me: &Figure, d2: u32) -> bool {
    let (min, max) = blow_reach(me);
    out_of_reach(d2, min, max) == 0
}

/// How far outside its reach `gap` puts a target: 0 inside `min..=max` (squared distances, with
/// one to spare), else the excess (0x0075B500).
pub(crate) fn out_of_reach(distance_sq: u32, min: u32, max: u32) -> u32 {
    if distance_sq + 1 < min * min {
        return min * min - distance_sq;
    }
    if max * max + 1 < distance_sq {
        return distance_sq - max * max;
    }
    0
}

/// Jobs in which a figure is already fighting; the check does not retarget them.
fn is_fighting(id: JobId) -> bool {
    matches!(id.0, 39..=41 | 111 | 71 | 74)
}

/// How the player's side regards a figure (0x009687AF, from 0x006FEA22 and 0x006FEC73): the
/// minimap colours its dots by it. Moved to `sf-view` (verbatim) and re-exported here.
pub use sf_view::Standing;

/// A record's carried bytes with a 7-byte entry vector spliced in: the head (4 bytes), the
/// vector's count and cells, then the record's bytes after the empty vector (8 + 4) or zeros
/// when it has none. The vector is the one `0x006D7380` lists at placement (SAVE-01-T56).
fn entry_vector_bytes(c: &[u8], entries: &[crate::footprint::EntryCell]) -> Vec<u8> {
    let head: [u8; 4] = c
        .get(0..4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .unwrap_or([0; 4]);
    let tail: Vec<u8> = c
        .get(6..)
        .filter(|t| t.len() >= 12)
        .map(|t| t.get(..12).unwrap_or_default().to_vec())
        .unwrap_or_else(|| vec![0; 12]);
    let count = u16::try_from(entries.len()).unwrap_or(u16::MAX);
    let mut out = Vec::with_capacity(6 + entries.len() * 7 + tail.len());
    out.extend_from_slice(&head);
    out.extend_from_slice(&count.to_le_bytes());
    for e in entries {
        out.extend_from_slice(&e.cell.x.to_le_bytes());
        out.extend_from_slice(&e.cell.y.to_le_bytes());
        out.push(e.side);
        out.extend_from_slice(&e.occupant.to_le_bytes());
    }
    out.extend_from_slice(&tail);
    out
}

impl World {
    /// How `player` regards `f`: a figure of another clan is hostile (the engine's -100), else
    /// the sign of the relation from race 0 (the avatar's race) to the figure's relation race
    /// (0x0069B230). Without battle rules only the owner decides.
    pub fn standing_of(&self, player: u16, f: &Figure) -> Standing {
        // The clan byte's rule (0x006FE7B9's shape, MP-02-02): two owners are hostile only
        // when their clan bytes differ; a team-mate falls to the race relation.
        if f.owner != 0 && self.clan_of(f.owner) != self.clan_of(player) {
            return Standing::Hostile;
        }
        let Some(rules) = &self.battle else {
            return Standing::Neutral;
        };
        match rules.relation(0, self.relation_race_of(f)) {
            v if v > 0 => Standing::Friendly,
            0 => Standing::Neutral,
            _ => Standing::Hostile,
        }
    }

    /// How `player` regards a building (0x00968741, through 0x006DA4F0 / 0x006DA650): a building
    /// of another owner is hostile (every owner is its own clan), else the sign of the relation
    /// from race 0 to the building's relation race (0x006C6820, record `+0xB`). A building with no
    /// owner (0, the NPC side) is judged by its race alone, so an NPC building of a hostile race
    /// is hostile, not neutral. Without battle rules only the owner decides.
    pub fn standing_of_building(&self, player: u16, owner: u16, race: u8) -> Standing {
        // The clan byte's rule (0x006DA2C0, MP-02-02): different clans are hostile, a
        // team-mate's building falls to the race relation.
        if owner != 0 && self.clan_of(owner) != self.clan_of(player) {
            return Standing::Hostile;
        }
        let Some(rules) = &self.battle else {
            return Standing::Neutral;
        };
        match rules.relation(0, race) {
            v if v > 0 => Standing::Friendly,
            0 => Standing::Neutral,
            _ => Standing::Hostile,
        }
    }

    /// Whether `building` belongs to the player that owns figure `index` (both owners set and
    /// equal). Such a building is never attacked, whatever the figure's race: no battle pick, no
    /// order and no blow (r68 tower-r68, the owner's rule). The engine's figure-building test
    /// 0x006DA2C0 calls two sides hostile only when their player records' clan bytes (+0x14E)
    /// differ, and otherwise falls through to the race relation of the figure (its master's while
    /// a master is set and FOLLOW clear) against the building's race (0x006C6820). A charmed
    /// figure or a summon has its master's race there and stays friendly, but a monster of a
    /// hostile race owned by the player with no master (a dev-menu or script spawn) would pass
    /// that test and raze its own player's buildings. Ours closes that: a deviation, recorded in
    /// `docs/PARITY.md` "Own buildings". The same-owner half only: a team-mate's building is
    /// judged by the engine's 0x006DA2C0 rule ([`World::building_sides`]: the clan byte, then
    /// the race relation), so an allied player of a hostile race is no protected side.
    pub fn own_building(&self, index: u16, building: u16) -> bool {
        let Some(owner) = self.figure(index).map(|f| f.owner).filter(|&o| o != 0) else {
            return false;
        };
        self.rts
            .records
            .get(&building)
            .is_some_and(|r| r.owner == owner)
    }

    /// Whether the attack validator's kind-2 arm (0x006F85B2 through `0x006DA2C0`) calls
    /// `building` hostile to figure `index`: the engine's clan-then-relation test
    /// ([`World::building_sides`]), with the r68 own-owner rule kept ([`World::own_building`]).
    pub(crate) fn building_attack_hostile(&self, index: u16, building: u16) -> bool {
        !self.own_building(index, building)
            && self
                .building_sides(index, building)
                .is_some_and(|(_, hostile)| hostile)
    }

    /// Whether another live figure of a player hostile to `player` by clan stands
    /// (`0x0096797A`'s scan, MP-02-04): the win test's player half - a team-mate never
    /// blocks it. The engine counts a player's reserved avatar slot too (`0x00679D20`,
    /// not read: ours counts live figures only).
    pub fn hostile_player_alive(&self, player: u16) -> bool {
        let my_clan = self.clan_of(player);
        self.figures().any(|(_, f)| {
            let owner = f.owner;
            owner != 0
                && owner != player
                && self.clan_of(owner) != my_clan
                && !f.is_free()
                && !f.has_flag(figure_flags::DEAD)
        })
    }

    /// Whether a building of another owner and a hostile relation race stands: the
    /// neutral-hostile-building half of the free game's win test (`0x0096797A` scans the
    /// `0x34`-stride record table, `0x006DA390`; the stride is the 52-byte building record, so
    /// the table is [`crate::rts::RtsState::records`]). A building's race is judged from race 0
    /// ([`World::standing_of_building`]), so a neutral building of a hostile race counts.
    pub fn hostile_neutral_building(&self, player: u16) -> bool {
        self.rts.records.values().any(|r| {
            r.health > 0
                && r.owner == 0
                && self.standing_of_building(player, r.owner, r.race) == Standing::Hostile
        })
    }

    /// Whether the figure's race is an animal (chunk 2022 `Flags` bit 3, 0x0066DA20): the
    /// minimap leaves animals out unless they are hostile.
    pub fn is_animal(&self, f: &Figure) -> bool {
        self.handlers.spells.race_flags(self.relation_race_of(f)) & crate::spells::mind::RACE_ANIMAL
            != 0
    }

    /// Give the world the data the battle check reads. Without it the hook never fires.
    pub fn set_battle_rules(&mut self, rules: BattleRules) {
        self.battle = Some(rules);
    }

    /// The enemy `index` would pick right now, without starting anything.
    pub fn battle_pick(&self, index: u16) -> Option<u16> {
        self.battle_pick_action(index).map(|(target, _)| target)
    }

    /// The enemy and the weapon action `index` would fight it with (0x0075C5C1's weapon slots,
    /// COMBAT-01-10, AI-01-17): the check's own comparison ([`World::battle_compare`]) asked
    /// without the spells and without the jitter, so that a question does not move the world's
    /// stream. The check itself draws ([`World::battle_choose`]).
    pub fn battle_pick_action(&self, index: u16) -> Option<(u16, AttackKind)> {
        self.battle_pick_action_except(index, None)
    }

    /// [`World::battle_pick_action`] skipping `except` (a figure the caller wants left out).
    pub fn battle_pick_action_except(
        &self,
        index: u16,
        except: Option<u16>,
    ) -> Option<(u16, AttackKind)> {
        self.battle.as_ref()?;
        let figures = crate::figure_index::take_for(self);
        let source = CandidateSource::Indexed(&figures);
        self.weapon_pick(index, except, &source).0
    }

    /// The jitterless weapon pick and the list it was made from, off `source`.
    fn weapon_pick(
        &self,
        index: u16,
        except: Option<u16>,
        source: &CandidateSource<'_>,
    ) -> (Option<(u16, AttackKind)>, BattleList) {
        let list = self.battle_list(index, except, source);
        let best = self.battle_compare(index, &list, true, &[], source, &mut |_| 0);
        let pick = match best.choice() {
            Some(Action::Weapon(target, kind)) => Some((target, kind)),
            _ => None,
        };
        (pick, list)
    }

    /// The ids the battle check's candidate list holds for `index` - the engine's per-figure
    /// enemy vector at `+0xACD0` (AI-01-41, written each check; the spell filter's `enemy()` test
    /// reads its length, `0x007616AE` at `+0x1FA0`). One entry per figure.
    pub(crate) fn battle_enemy_list(&self, index: u16) -> Vec<u16> {
        if self.battle.is_none() {
            return Vec::new();
        }
        let figures = crate::figure_index::take_for(self);
        self.battle_list(index, None, &CandidateSource::Indexed(&figures))
            .known
    }

    /// The battle check's choice for `index` (0x0075F14C and 0x0075C5C1): the candidate list and the
    /// best of all its actions against it, weapons and spells in one comparison, each scored
    /// candidate drawing its `rand(5)` from the world's stream.
    fn battle_choose(&mut self, index: u16) -> (Best, BattleList) {
        if self.battle.is_none() {
            return (Best::default(), BattleList::default());
        }
        let spells = self.ai_spell_slots(index);
        let mut rng = self.rng;
        let figures = crate::figure_index::take_for(self);
        let source = CandidateSource::Indexed(&figures);
        let list = self.battle_list(index, None, &source);
        // The avatar's and a rune hero's own casting is ours (0x0075ADD5 refuses both) and belongs
        // to a fight: with no enemy about they keep their mana (docs/PARITY.md "Auto-attack").
        let ours = self.figure(index).is_some_and(|f| {
            f.job.task == crate::figure::KIND_AVATAR || f.job.task == crate::heroes::KIND_HERO
        });
        let spells: &[u16] = if ours && list.enemies.is_empty() {
            &[]
        } else {
            &spells
        };
        let best = self.battle_compare(index, &list, true, spells, &source, &mut |n| rng.draw(n));
        self.rng = rng;
        (best, list)
    }

    /// The entry cells of building `id` (the record's 7-byte vector at `+0x1D`): a saved record's
    /// own list, else the cells the engine lists at placement from the type's footprint
    /// (0x006D7380, [`crate::footprint::Mask::building_entries`]). `None` when the building is
    /// unknown or no footprint catalogue is loaded (headless fixtures), so callers can tell
    /// "no entries" from "not known".
    pub(crate) fn building_entry_cells(&self, id: u16) -> Option<Vec<crate::footprint::EntryCell>> {
        let mut entries = self.raw_entry_cells(id)?;
        for e in &mut entries {
            let word = self
                .rts
                .entry_claims
                .get(&(id, e.cell.x, e.cell.y))
                .copied()
                .unwrap_or(e.occupant);
            e.occupant = if self.claim_is_live(word, id) {
                word
            } else {
                0
            };
        }
        Some(entries)
    }

    /// Whether the claim `word` still holds on building `id`: the claimer is a live figure whose
    /// job still targets that building (the engine clears the word when the figure leaves,
    /// 0x006DA9C0; ours reads a left claim as free).
    fn claim_is_live(&self, word: u16, id: u16) -> bool {
        word != 0
            && self.figure(word).is_some_and(|f| {
                let targets = |t: &crate::job::JobTarget| t.kind == 2 && t.index == id;
                crate::spells::alive(f) && (targets(&f.job.target) || targets(&f.next_job.target))
            })
    }

    /// The entry list as stored or derived, with the claim words as stored.
    fn raw_entry_cells(&self, id: u16) -> Option<Vec<crate::footprint::EntryCell>> {
        let r = self.rts.records.get(&id)?;
        let c = &r.carried;
        let n = c.get(4..6).map_or(0, |b| {
            usize::from(u16::from_le_bytes(b.try_into().unwrap_or([0; 2])))
        });
        if n > 0 {
            if let Some(list) = c.get(6..6 + n * 7) {
                return Some(
                    list.as_chunks::<7>()
                        .0
                        .iter()
                        .map(|e| crate::footprint::EntryCell {
                            cell: Cell::new(
                                u16::from_le_bytes([e[0], e[1]]),
                                u16::from_le_bytes([e[2], e[3]]),
                            ),
                            side: e[4],
                            occupant: u16::from_le_bytes([e[5], e[6]]),
                        })
                        .collect::<Vec<_>>(),
                );
            }
        }
        let catalog = self.rts.footprints.as_deref()?;
        Some(crate::footprint::entry_cells(
            &self.grid, catalog, r.cell, r.kind, r.angle,
        ))
    }

    /// The nearest entry cell of building `id` the figure `checker` can use (0x006D9C40 and
    /// 0x006D9EC0): in the checker's sector, and either free of other figures or - with
    /// `allow_occupied` - any; the nearest by the engine distance, the first of equals. The outer
    /// `None` means the entry list is not known (see [`Self::building_entry_cells`]); the inner
    /// `None` that no entry qualifies (the engine's empty record).
    pub(crate) fn nearest_entry_cell(
        &self,
        id: u16,
        checker: u16,
        allow_occupied: bool,
    ) -> Option<Option<Cell>> {
        let entries = self.building_entry_cells(id)?;
        let me = self.figure(checker)?;
        let sector = self.grid.sector(me.cell);
        let mut best: Option<(u16, Cell)> = None;
        for e in entries {
            if e.cell == Cell::new(0, 0) || self.grid.sector(e.cell) != sector {
                continue;
            }
            // The claim test of 0x006D9C40/0x006D9EC0: free (0), the checker's own, or - with
            // `allow_occupied` - anything.
            if !allow_occupied && e.occupant != 0 && e.occupant != checker {
                continue;
            }
            let d = crate::buildings::engine_distance(me.cell, e.cell);
            if best.is_none_or(|(b, _)| d < b) {
                best = Some((d, e.cell));
            }
        }
        Some(best.map(|(_, c)| c))
    }

    /// A figure takes the nearest free entry of building `id` (0x006E4240 at the start of the
    /// attack: 0x006D9EC0 picks, 0x006C84C0 writes the claim): the claim is recorded (also in the
    /// record's own vector, [`Self::set_entry_claim`]) and the entry's cell returned. `None` when
    /// the entries are unknown or none is free.
    pub(crate) fn claim_entry(&mut self, id: u16, figure: u16) -> Option<Cell> {
        let cell = self.nearest_entry_cell(id, figure, false)??;
        self.set_entry_claim(id, cell, figure);
        Some(cell)
    }

    /// Take an entry claim for `figure` on the 7-byte vector cell `cell` of `building`
    /// (0x006C84C0 writes the occupant word with the claim): the claim goes into
    /// [`RtsState::entry_claims`] and its word into the record's own vector, so a save writes it
    /// in chunk `0x0A` (SAVE-01-T56) and the world's bytes are the ones a load reads back. A
    /// record with no vector gets the cells the engine lists at placement (0x006D7380) first.
    pub fn set_entry_claim(&mut self, building: u16, cell: Cell, figure: u16) {
        let record = self.rts.records.get(&building).map(|record| {
            let c = &record.carried;
            let n = c
                .get(4..6)
                .and_then(|b| <[u8; 2]>::try_from(b).ok())
                .map_or(0, |b| usize::from(u16::from_le_bytes(b)));
            (c.clone(), n)
        });
        let carried = match record {
            None => None,
            Some((c, n)) if n > 0 && c.len() >= 6 + n * 7 => Some(c),
            Some((c, _)) => self
                .building_entry_cells(building)
                .map(|entries| entry_vector_bytes(&c, &entries)),
        };
        if let Some(mut carried) = carried {
            let n = carried
                .get(4..6)
                .and_then(|b| <[u8; 2]>::try_from(b).ok())
                .map_or(0, |b| usize::from(u16::from_le_bytes(b)));
            for k in 0..n {
                let at = 6 + k * 7;
                let Some(entry) = carried.get_mut(at..at + 7) else {
                    break;
                };
                let x = entry
                    .get(0..2)
                    .and_then(|b| <[u8; 2]>::try_from(b).ok())
                    .map(u16::from_le_bytes);
                let y = entry
                    .get(2..4)
                    .and_then(|b| <[u8; 2]>::try_from(b).ok())
                    .map(u16::from_le_bytes);
                if (x, y) == (Some(cell.x), Some(cell.y)) {
                    if let Some(word) = entry.get_mut(5..7) {
                        word.copy_from_slice(&figure.to_le_bytes());
                    }
                }
            }
            if let Some(record) = self.rts.records.get_mut(&building) {
                record.carried = carried;
            }
        }
        self.rts
            .entry_claims
            .insert((building, cell.x, cell.y), figure);
    }

    /// Put a save's entry claims back (SAVE-01-T56): the map, and each live claim's word in its
    /// record's own vector, so the world is the one the next save writes. The records must be in
    /// (the app calls this after `rtssave::apply`); without one the claim waits in the map.
    pub fn adopt_entry_claims(&mut self, claims: BTreeMap<(u16, u16, u16), u16>) {
        self.rts.entry_claims = claims;
        let claims: Vec<((u16, u16, u16), u16)> = self
            .rts
            .entry_claims
            .iter()
            .map(|(k, v)| (*k, *v))
            .collect();
        for ((building, x, y), figure) in claims {
            self.set_entry_claim(building, Cell::new(x, y), figure);
        }
    }

    /// Drop the claims whose figure left the building (0x006DA9C0 clears the word when the figure
    /// leaves; ours reads a left claim as free and clears it here, once a tick). A claim whose
    /// figure was dropped from the world is ended the same way.
    pub(crate) fn entry_claims_pass(&mut self) {
        let ended: Vec<(u16, u16, u16)> = self
            .rts
            .entry_claims
            .iter()
            .filter(|((building, _, _), figure)| !self.claim_is_live(**figure, *building))
            .map(|(key, _)| *key)
            .collect();
        for (building, x, y) in ended {
            self.rts.clear_entry_claim(building, x, y);
        }
    }

    /// The enemy building a melee figure whose race's `Flags` carries bit 5 would fight (RACE-01-10:
    /// the battle check's enemy-building pass, the second scan of 0x0075C5C1, the `EnemyBuilding`
    /// list). `None` unless the race has the bit (`0x0066DAC0`, `(Flags >> 5) & 1`), the figure is
    /// an ordinary one (not the main character, not a civilian, not amok, not holding position)
    /// and it perceives a hostile building within its vision. The pick is the cheapest by
    /// `(gap + 1) * (dist / 5 + 1)`, the defence types weighted x10 and the rest x100
    /// (`0x006C71B0`, `is_defence`).
    ///
    /// The perception is the engine's (r48 round 3): the `EnemyBuilding` list (base `+0x2F48`,
    /// count `+0x3EE8`) is filled by the area scan `0x0075E491`'s **hostile branch** (`0x0075E58C`:
    /// `mov ecx,[obj]; add ecx,0x2F48; call 0x0075DCC0(id)`), which walks the spatial grid within
    /// the checker's **vision range** (`+0x3F16`, `FUN_00718290`/`FUN_007195D0`/`FUN_00718CA0`), and
    /// adds every valid building record (`0x00679C60`, a 0x34-byte building record field) that is
    /// **hostile** to the checker by `0x006DA2C0` (two non-zero differing owners, else the relation
    /// matrix). A friendly one goes to the `FriendBuilding` list (`+0x1FA4`). The "current action is
    /// a blow" gate is the figure's melee-capable action.
    pub fn battle_pick_building(&self, index: u16) -> Option<u16> {
        self.building_choice(index, false).map(|(id, _)| id)
    }

    /// [`World::battle_pick_building`]'s pick with its cost on the check's scale. `defences_only`
    /// is the building pass's own gate (0x0075C5C1): a check whose pick holds the stone record its
    /// own scan kept (kind 3), or a scout (AI bit 0x40), takes nothing but the defence kinds of
    /// 0x006C71B0 (RTS-01-118). The store is cleared at the start of every check (0x007631C9).
    fn building_choice(&self, index: u16, defences_only: bool) -> Option<(u16, u64)> {
        self.battle.as_ref()?;
        let me = self.figure(index)?;
        let own = me.owner;
        if me.hold
            || crate::experience::is_avatar(me)
            || self.runs_amok(index)
            || crate::rts::engine_is_civilian(me.job.task)
            || me.job.action_type == crate::figure::RANGED_ACTION
        {
            return None;
        }
        let race = self.relation_race_of(me);
        if self.handlers.spells.race_flags(race) & crate::race::flags::ATTACKS_BUILDINGS == 0 {
            return None;
        }
        let vis = u32::from(
            self.battle
                .as_ref()
                .map_or(0, |r| r.vis_range(race, self.daylight())),
        );
        if vis == 0 {
            return None;
        }
        let (blow_min, blow_max) = blow_reach(me);
        let mut best: Option<(u64, u32, u16)> = None;
        for (&id, r) in &self.rts.records {
            // A fallen building (life 0, in its sink window) is no target: its owner word stays in
            // the record until the teardown (0x006D85E0 never writes it, RTS-01-105), and a blow
            // on a building without life takes nothing (0x006D6D80).
            if r.health == 0 {
                continue;
            }
            let defence = crate::ai::attack_target::is_defence(r.kind);
            if defences_only && !defence {
                continue;
            }
            // A player's own building is never a target, whatever the checker's race (the
            // owner's rule, PARITY "Own buildings"; see [`World::own_building`]).
            if own != 0 && r.owner == own {
                continue;
            }
            // The area scan's hostile test (0x006DA2C0): two non-zero, differing clan bytes are
            // hostile, else the relation from the checker's race to the building's relation race.
            if !self
                .building_sides(index, id)
                .is_some_and(|(_, hostile)| hostile)
            {
                continue;
            }
            let dist = heuristic(me.cell, r.cell);
            if dist > vis {
                continue;
            }
            // The melee arm's entry test (0x75DA9B, 0x006D9EC0): unless the checker already
            // fights this building, one of its entry cells must lie in the checker's sector and
            // be free of every other figure, else the cost is zero and the building is skipped.
            let fighting_it = me.job.target.kind == 2 && me.job.target.index == id;
            if !fighting_it && self.nearest_entry_cell(id, index, false) == Some(None) {
                continue;
            }
            let d2 = distance_squared(me.cell, r.cell);
            let weight: u64 = if defence { 10 } else { 100 };
            // The pass starts from the check's own 10 and doubles it for a building that is not
            // the current target.
            let base: u64 = if fighting_it { 10 } else { 20 };
            let cost = u64::from(out_of_reach(d2, blow_min, blow_max) + 1)
                * u64::from(dist / 5 + 1)
                * weight
                * base;
            let key = (cost, d2, id);
            if best.is_none_or(|b| key < b) {
                best = Some(key);
            }
        }
        best.map(|(cost, _, id)| (id, cost))
    }

    /// The held monument or bindstone the battle check's stone scan keeps (0x0075EDA1, RTS-01-66,
    /// RTS-01-118). The scan walks every special of the map and keeps the ones that are held (owner
    /// non-zero, 0x00755060), still have power (0x00755180), are hostile to the checker (0x0069B5E0
    /// kind-3: the owner's clans differ, else the checker's relation race against race 0 is
    /// negative, [`World::monument_hostile`]) and stand inside its vision (squared distance
    /// within `vis^2 + 1`, 0x0075B500).
    ///
    /// **One cost accumulator runs over the whole walk**: it starts at 1 and is never reloaded. Per
    /// kept stone, in this order: `<<= 1` unless the stone is the checker's current kind-3 target
    /// (AI +0x3F48/+0x3F49); `*= 1 + gap`, the out-of-reach measure of the fixed 1..1 band
    /// (0x0075B500 through 0x007644D0); then, for a stone that is not the current target, the
    /// nearest-free-slot search 0x006BBF70 and `<<= 1` again when 0x006FED60 accepts its answer
    /// (both cell words non-zero). A search that finds no slot sets the cost to 0 and the store
    /// writes -1 (0xFFFFFFFF): the store writes that stone's record with -1 whatever the best
    /// holds, so a stone the figure could not stand beside still overwrites the pick. Because the
    /// accumulator carries, an unreachable stone's -1 makes the next stone multiply a wrapped
    /// value, so the stored cost depends on the order of the specials whenever two are seen at
    /// once.
    ///
    /// The gates are the scan's own (RTS-01-118): the checker holds a blow in its action slots
    /// ([`Figure::has_blow_action`], 0x00679E30 per slot - whatever its job is doing), it is not the avatar (+0x3F2C, task 0xA), not a hero (+0x3F30,
    /// `bHero`, kind 9), no civilian (0x00679CC0) and not amok (AI byte 0x80). **No formation
    /// gate is here**: the formation exclusion is the battle hook's (a member off its slot skips
    /// the hook, FIG-JOB-T3), so a formation member whose formation has arrived (or an Attack
    /// wave member on its slot) reaches this scan and can pick a held stone. `hold` is ours
    /// (PARITY "Hold position"). **No race `Flags` bit is asked** (the building pass asks bit 5):
    /// a goblin camper that stands beside the stone attacks it.
    ///
    /// The caller runs this only when the check found **no enemy candidate** (AI +0x1FA0 == 0,
    /// RTS-01-118): a stone and a figure fight never compete in one check. The engine keeps the
    /// store (+0x12A00..08) in the one AI object every figure's check shares, and the check's
    /// reset (0x007631C9) clears the **whole record** first: its call
    /// `0x0075E390(this + 0x12A00, 0, 0, (0, 0))` (instructions 0x0076333C..0x0076334F) writes
    /// type 0 at +0x12A00, id 0 at +0x12A01 and the cell (0, 0) at +0x12A03 (the decompiler
    /// dropped the `this` of that call), then zeroes the cost +0x12A08. So +0x12A01 is 0 at the
    /// start of every figure's check: no stone seen earlier, by this or another figure, carries
    /// over. Within one check a stone the scan kept closes the building pass to the defence
    /// kinds of 0x006C71B0 ([`World::building_choice`]); a cheaper tower replaces the stone, and
    /// a scout (AI bit 0x40) takes only defences.
    ///
    /// The scan's comparison is against `0xFFFFFFFF` that is initialised once and **never
    /// updated** (the disassembled 0x0075EDA1 has only its initialisation and its compare): every
    /// stone with a stored cost below -1 overwrites the store, and a failing standing-place test
    /// overwrites it with -1. So the **last kept stone of the walk** is kept, not the cheapest;
    /// the accumulator still carries over the walk, which decides the stored cost (and the
    /// diagnostic flag), and a stone that failed its standing place leaves -1 for the next stone's
    /// multiplication.
    pub fn battle_pick_monument(&self, index: u16) -> Option<u16> {
        self.stone_choice(index).map(|(id, _)| id)
    }

    /// Whether the check scans the stones for `index` at all (the gates of 0x0075C5C1's block at
    /// the end of a melee slot, less the empty enemy list the caller tests).
    fn scans_stones(&self, index: u16) -> bool {
        self.battle.is_some()
            && self.figure(index).is_some_and(|me| {
                !(me.hold
                    || crate::experience::is_avatar(me)
                    || me.job.task == crate::figure::KIND_HERO
                    || crate::rts::engine_is_civilian(me.job.task)
                    || self.runs_amok(index)
                    || !me.has_blow_action())
            })
    }

    /// [`World::battle_pick_monument`]'s stone with its stored cost; `u32::MAX` is a stone without a
    /// standing place.
    fn stone_choice(&self, index: u16) -> Option<(u16, u32)> {
        if !self.scans_stones(index) {
            return None;
        }
        let me = self.figure(index)?;
        let me_cell = me.cell;
        let (target_kind, target_index) = (me.job.target.kind, me.job.target.index);
        let race = self.relation_race_of(me);
        let vis = u32::from(
            self.battle
                .as_ref()
                .map_or(0, |r| r.vis_range(race, self.daylight())),
        );
        // The store: the scan's `best` starts at -1 and is never lowered (see the doc above), so
        // every kept stone below -1 overwrites the pick; a standing-place failure writes too.
        let mut cost: u32 = 1;
        let mut store: Option<(u16, u32)> = None;
        for (&id, m) in self.rts.monuments.iter().filter(|_| vis > 0) {
            if m.power == 0 {
                continue;
            }
            // The kind-3 arm of 0x0069B5E0, shared with the attack validator and the quick bar:
            // an ownerless stone is no target, another clan's is hostile whatever its race, and
            // the same clan falls to the checker's relation race against race 0.
            if !self.monument_hostile(me, m) {
                continue;
            }
            let d2 = distance_squared(me_cell, m.cell);
            if d2 > vis * vis + 1 {
                continue;
            }
            let already = target_kind == 3 && target_index == id;
            // The first doubling is skipped for the stone the checker is on; the multiply is
            // always taken.
            if !already {
                cost = cost.wrapping_shl(1);
            }
            cost = cost.wrapping_mul(out_of_reach(d2, 1, 1).wrapping_add(1));
            let mut failed = false;
            if !already {
                // 0x006BBF70's nearest free slot, accepted by 0x006FED60 only when both cell words
                // are non-zero; a failure sets the accumulator to 0, stored as -1.
                if self.monument_free_slot(index, id).is_some() {
                    cost = cost.wrapping_shl(1);
                } else {
                    cost = 0;
                    failed = true;
                }
            }
            // A cost of 0 reads as -1, from the failed test or from a product that wrapped.
            if cost == 0 {
                cost = u32::MAX;
            }
            // `cost < best` with best still -1: every cost except the wrapped -1 writes; the -1
            // arm writes only when the standing-place test failed (0x0075EDA1's `local_30`).
            if failed || cost != u32::MAX {
                store = Some((id, cost));
            }
        }
        store
    }

    /// The nearest slot cell of `object` that no figure holds, in the checker's own walk sector
    /// (0x006BBF70: the slot list's nearest free entry, its {x, y} words non-zero). `None` when
    /// its sector has no slot or every one is held (0x00755700).
    pub(crate) fn monument_free_slot(&self, index: u16, object: u16) -> Option<Cell> {
        let m = self.rts.monuments.get(&object)?;
        let own = self.figure(index)?.cell;
        let sector = self.grid.sector(own);
        self.monument_slots(m)
            .into_iter()
            .filter(|&c| c != Cell::default())
            .filter(|&c| self.grid.sector(c) == sector)
            .filter(|&c| !self.slot_held_by_other(c, object, index))
            .min_by_key(|&c| crate::buildings::engine_distance(c, own))
    }
    /// The friendly half of the area scan (0x0075E491 at 0x0075E5A2): the figures the checker
    /// perceives attacking a **damaged building of its own side**. For every building record in
    /// its vision (`0x00718CA0` over the grid, radius `+0x3F16`) that is valid (`0x00679C60`,
    /// life > 0), **friendly** (`0x006DA420`: two set owners of different player clan bytes are
    /// never friendly, else a positive relation from the checker's race to the building's) and
    /// **damaged** - the record's life word differs from its
    /// current maximum (`0x006C7500`: `+0x11` against `+0x13`) - the building's 7-byte entry list
    /// (`0x006C6490` count, `0x006C6460` entry) holds the figures in its entries; each one that is
    /// a valid figure (`0x005BE4D0`) in **job 40** (`0x00679290`, the attack job) and hostile to
    /// the checker (`0x006FE7B9`) joins the checker's `Enemies` list and raises the AI word at
    /// `+0x129E4`. That word is the decision's second may-move grant (0x0075BB20), so the owner's
    /// warriors go and answer the attack on their building.
    ///
    /// Ours reads the entries as the record's own vector (`building_entry_cells`: the 7-byte list
    /// a save carries, else the footprint's entry cells with their claims), so the attacker is the
    /// figure that claimed an entry to hit the building (`0x006E4240`). No line-of-sight or sector
    /// filter: the vision radius is the scan's only range test.
    pub(crate) fn building_defenders(&self, index: u16) -> Vec<u16> {
        let mut found: Vec<u16> = Vec::new();
        let Some(me) = self.figure(index) else {
            return found;
        };
        let Some(rules) = self.battle.as_ref() else {
            return found;
        };
        let vis = u32::from(rules.vis_range(me.race, self.daylight()));
        if vis == 0 {
            return found;
        }
        for (&id, r) in &self.rts.records {
            if r.health == 0 || r.health >= r.life_current_max {
                continue;
            }
            if heuristic(me.cell, r.cell) > vis {
                continue;
            }
            // The friendly test (0x006DA420), shared with the siege aura's kind-1 arm.
            if !self
                .building_sides(index, id)
                .is_some_and(|(friendly, _)| friendly)
            {
                continue;
            }
            for e in self.building_entry_cells(id).unwrap_or_default() {
                let crew = e.occupant;
                if crew == 0 || found.contains(&crew) {
                    continue;
                }
                let Some(t) = self.figure(crew) else {
                    continue;
                };
                if !crate::spells::alive(t) || t.job.id != JobId::HIT_TARGET {
                    continue;
                }
                if self.enemies(me, t) {
                    found.push(crew);
                }
            }
        }
        found
    }

    /// The engine's two figure-to-building side tests as one answer, `(friendly, hostile)`
    /// (`0x006DA420` / `0x006DA2C0`; `None` when the figure or the building is gone). Both share
    /// the mirror gate: two set owners whose player clan bytes (`+0x14E`) differ are hostile and
    /// never friendly; otherwise the sign of the relation from the checker's relation race to
    /// the building's race decides (0 is neutral, neither). The owner words are never compared
    /// for equality - a building of the checker's own owner whose race ranks hostile is not
    /// friendly, and another owner's building on the same clan byte is friendly when its race
    /// ranks friendly (RACE-01, read again 2026-12-18). Used by the area scan's friendly half
    /// ([`World::building_defenders`]), the siege aura's kind 1 / 2 arms (SPELL-01-33), the
    /// battle check's building pick, the attack validator and the quick bar's object relation.
    pub fn building_sides(&self, index: u16, building: u16) -> Option<(bool, bool)> {
        let me = self.figure(index)?;
        let rec = self.rts.records.get(&building)?;
        if me.owner != 0 && rec.owner != 0 && self.clan_of(me.owner) != self.clan_of(rec.owner) {
            return Some((false, true));
        }
        let race = self.relation_race_of(me);
        let relation = self
            .battle
            .as_ref()
            .map_or(0, |rules| rules.relation(race, rec.race));
        Some((relation > 0, relation < 0))
    }

    /// The hostility test of a special object (`0x0069B5E0`'s kind-3 arm, the target-record test
    /// shared by the stone scan, the attack validator and the quick bar): an ownerless stone
    /// (`monument.owner == 0`, no slot owner) is no hostile target; when the figure's owner and
    /// the stone's owner are set and their clans (`0x00678D30`) differ it is hostile; otherwise
    /// the relation from the figure's relation race (`0x0069B230`) to race 0 decides, below 0
    /// hostile. The stone's own race is not read.
    pub fn monument_hostile(&self, figure: &Figure, monument: &crate::rts::Monument) -> bool {
        if monument.owner == 0 {
            return false;
        }
        if figure.owner != 0 && self.clan_of(monument.owner) != self.clan_of(figure.owner) {
            return true;
        }
        self.battle
            .as_ref()
            .is_some_and(|rules| rules.relation(self.relation_race_of(figure), 0) < 0)
    }

    /// The decision's may-move word (0x0075BB20) for `index`, with the pick's may-hunt word
    /// (`+0x129D8`): only a warrior (kind 9..=12, `0x005C1510`) that is no tower (0x20000), not
    /// amok (AI byte 0x80, 0x006CAAC0) **and not the main character** (`bMainChar` `+0x3F2C`,
    /// kind 10) may walk at an enemy out of its band, and only when one of the three grants holds -
    /// the pick accepted an entry carrying hate, the checker perceives the attacker of a damaged
    /// building of its side (`+0x129E4`, [`World::building_defenders`]) or it is an ownerless figure
    /// whose race is no scout (AI byte 0x40 clear). The avatar's own walk is not this word's
    /// (COMBAT-01-33/-40): [`World::setting_chase`] gives it, and only when the player's setting
    /// asks for it.
    fn may_move(&self, index: u16, may_hunt: bool) -> bool {
        let Some(me) = self.figure(index) else {
            return false;
        };
        (9..=12).contains(&me.job.task)
            && me.job.task != crate::figure::KIND_AVATAR
            && me.flags & NOT_TARGETABLE == 0
            && !self.runs_amok(index)
            && (may_hunt
                || !self.building_defenders(index).is_empty()
                || (me.ai_flags & crate::ai::ai_flags::SCOUT == 0 && me.owner == 0))
    }

    /// Job 40's cycle end with the target outside the blow's band (FIG-JOB-56): the check that
    /// runs just before it decides, so this is the battle check's own score
    /// ([`World::battle_choose`], the current target's rank doubled by 0x0075E982) followed by
    /// the decision (0x0075BB20):
    ///
    /// - a winner inside the action's band is blown at once (0x006F4475) - the enemy the figure is
    ///   on when it is still the cheapest, or another one that scored better;
    /// - one outside it is chased again (0x006F4916) while the figure may move and the target
    ///   stands inside the 40-cell leash (0x0075BB20's `0x28`); the chase at a **new** enemy is the
    ///   starter's (`begin_auto_hunt`, with its one point of hate), the chase at the target the
    ///   figure is already on is the plain walk (0x006E3660, [`World::start_hunt`]);
    /// - otherwise the stand-down 0x007607A7 runs (clear GOT_AGGRO and the retreat flag, then job
    ///   6 to the base point or the base dispatch).
    ///
    /// A sold stone is never picked here: the stone scan's gate is an **empty** enemy list
    /// (RTS-01-118), and the check just found one.
    pub(crate) fn repick_at_cycle_end(&mut self, index: u16) -> BattleOutcome {
        let (best, list) = self.battle_choose(index);
        self.take_up(index, best, list.may_hunt)
    }

    /// Act on the check's choice for a figure that is already in a fight ([`World::
    /// repick_at_cycle_end`]).
    fn take_up(&mut self, index: u16, best: Best, may_hunt: bool) -> BattleOutcome {
        let Some(f) = self.figure(index) else {
            return BattleOutcome::None;
        };
        // A manual order keeps its target: `hit_target` starts its own hunt before this.
        if f.job.flags & job_flags::MANUAL_HIT_TARGET != 0 {
            return BattleOutcome::None;
        }
        let current =
            (f.job.target.kind == 1 && f.job.target.index != 0).then_some(f.job.target.index);
        let (target, kind) = match best.choice() {
            Some(Action::Weapon(target, kind)) => (target, kind),
            Some(Action::Cast(cast)) => {
                return if self.order_ai_cast(index, cast) {
                    BattleOutcome::Cast(cast.target)
                } else {
                    BattleOutcome::None
                };
            }
            None => {
                self.stand_down(index);
                return BattleOutcome::StandDown;
            }
        };
        let (Some(me), Some(t)) = (self.figure(index), self.figure(target)) else {
            return BattleOutcome::None;
        };
        let cell = t.cell;
        let base = me.cell;
        let in_reach = self.pick_in_reach(index, target, kind);
        if in_reach {
            match kind {
                AttackKind::Melee => self.begin_auto_attack(index, target),
                AttackKind::Ranged => self.begin_ranged(index, target),
            }
            if let Some(f) = self.figure_mut(index) {
                f.flags |= figure_flags::GOT_AGGRO;
                f.job.flags |= job_flags::RUN_MODE;
                f.flags &= !figure_flags::REDO;
            }
            return BattleOutcome::Attack(target);
        }
        let leash_max = self.action_max(me, kind);
        // The setting's chase is the idle check's arm run again (PARITY "Auto-attack", ours): the
        // engine's may-move word refuses the avatar's kind (`bMainChar` `+0x3F2C`), so a chase a
        // mode >= 1 started would end at this cycle without it (owner 2026-12-02).
        if self.setting_chase(index, target) {
            if Some(target) == current {
                self.start_hunt(index, cell);
            } else {
                self.begin_auto_hunt(index, target, cell);
            }
            if let Some(f) = self.figure_mut(index) {
                f.flags |= figure_flags::GOT_AGGRO;
                f.job.flags |= job_flags::RUN_MODE;
                f.flags &= !figure_flags::REDO;
            }
            self.mark_avatar_chase_base(index, base);
            return BattleOutcome::Hunt(target);
        }
        if !self.may_move(index, may_hunt) || !self.within_leash(index, cell, leash_max) {
            self.stand_down(index);
            return BattleOutcome::StandDown;
        }
        if Some(target) == current {
            self.start_hunt(index, cell);
        } else {
            self.begin_auto_hunt(index, target, cell);
        }
        if let Some(f) = self.figure_mut(index) {
            f.flags |= figure_flags::GOT_AGGRO;
            f.job.flags |= job_flags::RUN_MODE;
            f.flags &= !figure_flags::REDO;
        }
        BattleOutcome::Hunt(target)
    }

    /// The hook of the per-pass loop (FIG-JOB-01): a figure whose job carries `CHECK_BATTLE` and
    /// that is not already fighting asks the battle AI and starts a fight if there is one to
    /// start. Returns what it did.
    pub fn battle_check(&mut self, index: u16) -> BattleOutcome {
        let Some(f) = self.figure(index) else {
            return BattleOutcome::None;
        };
        // A member of a formation that is still walking does not fight, unless the group is
        // attacking (activity 3; 0x0075AECF).
        if f.formation != 0
            && f.activity != 3
            && !self.formation_arrived(f.formation)
            && !self.formation_may_fight(f.formation, f.job.id)
        {
            return BattleOutcome::None;
        }
        if self.battle.is_none()
            || f.is_free()
            || f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
            || f.job.flags & job_flags::CHECK_BATTLE == 0
        {
            return BattleOutcome::None;
        }
        // An order in force is continued, not overridden: the check goes on with the remembered
        // target and action (the manual hit target mode, 0x0075AECF).
        if f.job.flags & job_flags::MANUAL_HIT_TARGET != 0 {
            return self.manual_check(index);
        }
        self.auto_battle_check(index)
    }

    /// The manual hit target mode of the battle check (0x0075AECF): the ordered attack or cast
    /// goes on at the figure's remembered target — the blow or the shot again, the walk after
    /// it, the cast again — and no other target is picked. Without a living order the flag is
    /// stale (a cast the AI started, an order the target outlived): drop it and check
    /// automatically, so the figure re-engages.
    fn manual_check(&mut self, index: u16) -> BattleOutcome {
        // An ordered building or stone (target kinds 2 and 3) is the remembered target as well: the
        // check takes no candidate and draws nothing, and the walk or the blow at it goes on
        // (0x0075AECF's manual word -> 0x0075BB20 with the target type of the order; T-001's
        // ordered building blow keeps the bit, 40 with 0xA4).
        if self.figure(index).is_some_and(|f| {
            matches!(f.job.target.kind, 2 | 3)
                && matches!(
                    f.job.id,
                    JobId::WALK_TO_ATTACK_BUILDING
                        | JobId::WALK_TO_ATTACK_MONUMENT
                        | JobId::HIT_TARGET
                )
        }) {
            return BattleOutcome::None;
        }
        let order = self.figure(index).and_then(|f| f.manual);
        let Some(m) = order else {
            if let Some(f) = self.figure_mut(index) {
                f.job.flags &= !job_flags::MANUAL_HIT_TARGET;
            }
            // No pick in this tick: the next check, flag now clear, runs the auto path.
            return BattleOutcome::None;
        };
        let Some(target) = self.figure(m.target).filter(|t| {
            !t.is_free() && !t.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
        }) else {
            // The ordered target is gone: the order is over (the kill usually cleared it
            // already), and whoever is in reach may be fought next.
            if let Some(f) = self.figure_mut(index) {
                f.manual = None;
                f.job.flags &= !job_flags::MANUAL_HIT_TARGET;
            }
            // The ordered target is gone: the order is over, and the next tick's check may pick.
            return BattleOutcome::None;
        };
        if m.action < MELEE_ACTION {
            let at = target.cell;
            return self.resume_cast(index, m, at);
        }
        // The ordered attack: the action is chosen again by the distance, as the order chose it
        // (0x006E2A50). `engage_manual` reads the target off the job record.
        //
        // A blow already under way against this target is left to its own cycle when the target
        // is still in the blow's reach: calling `engage_manual` there sets job 40 again with
        // REDO, and the handler then runs twice in the turn (once for the ordered job and once
        // for the redo), which resets a dual wielder's action and hand flag every tick
        // (FIG-JOB-T4 rule 2). Only the running in-reach blow is left alone: a target out of
        // reach takes the original's chase start from this check (0x0075A930 mode 1), and the
        // original still re-checks a chaser (job 39 has CHECK_BATTLE; the aim job 71 does not,
        // so its ticks do not call 0x0075AECF at all).
        let fighting_ordered = self.figure(index).is_some_and(|f| {
            f.job.id == JobId::HIT_TARGET
                && f.job.target.kind == 1
                && f.job.target.index == m.target
                && in_blow_reach(f, distance_squared(f.cell, target.cell))
        });
        let cell = target.cell;
        if let Some(f) = self.figure_mut(index) {
            f.job.target = crate::job::JobTarget {
                kind: 1,
                index: m.target,
                x: cell.x,
                y: cell.y,
            };
        }
        if fighting_ordered {
            return BattleOutcome::Continue(m.target);
        }
        self.engage_manual(index);
        // A new blow runs its handler in this pass, once: no redo round may follow (the auto path
        // clears the same flag after its start; the original job starter sets SKIP_ONCE). A chase
        // keeps its starter's redo so its first step is taken in this pass as before.
        if let Some(f) = self.figure_mut(index) {
            if f.job.id == JobId::HIT_TARGET {
                f.flags &= !figure_flags::REDO;
            }
        }
        match self.figure(index).map(|f| f.job.id) {
            Some(AIM) | Some(JobId::HIT_TARGET) | Some(JobId::HUNT_TARGET) => {
                BattleOutcome::Continue(m.target)
            }
            _ => BattleOutcome::None,
        }
    }

    /// The ordered cast goes again (INPUT-01-08: "138 -> 42 -> 103 again", the spell's own
    /// readiness gating the repeats): stand while it recharges or the mana is short, cast when
    /// the target is in range, walk after it when not.
    fn resume_cast(
        &mut self,
        index: u16,
        m: crate::figure::ManualOrder,
        at: Cell,
    ) -> BattleOutcome {
        let Some(f) = self.figure(index) else {
            return BattleOutcome::None;
        };
        let Some(spell) = self.handlers.spells.row(m.sub).cloned() else {
            if let Some(f) = self.figure_mut(index) {
                f.manual = None;
                f.job.flags &= !job_flags::MANUAL_HIT_TARGET;
            }
            return BattleOutcome::None;
        };
        let mana_ok = self.handlers.no_mana
            || f.stats.mana.current() >= i32::from(self.handlers.spells.mana_cost(f, &spell));
        if self.recharge_left(index, m.sub) > 0 || !mana_ok {
            return BattleOutcome::None;
        }
        if !in_cast_range(&spell, f.cell, at) {
            // Out of range: the cast order's own walk goes back to the target.
            let issued = self.issue(
                index,
                crate::orders::Order::Cast {
                    spell: m.sub,
                    target: crate::orders::CastTarget::Figure(m.target),
                },
                crate::orders::OrderMode::Now,
            );
            return if issued {
                BattleOutcome::Continue(m.target)
            } else {
                BattleOutcome::None
            };
        }
        if let Some(f) = self.figure_mut(index) {
            f.job.target = crate::job::JobTarget {
                kind: 1,
                index: m.target,
                x: at.x,
                y: at.y,
            };
            f.job.action_type = m.action;
            f.job.action_sub = m.sub;
            begin_pre_cast(f, at);
            // The chain is no longer an idle: without this the check fires again the moment
            // the wind-up's countdown expires and restarts it forever (the order path enters
            // the chain from job 125, whose entry already cleared the flag).
            f.job.flags &= !job_flags::CHECK_BATTLE;
        }
        BattleOutcome::Continue(m.target)
    }

    /// The automatic check: pick an enemy by hate and reach and start a fight (0x0075C5C1,
    /// 0x0075BB20), or stand down.
    fn auto_battle_check(&mut self, index: u16) -> BattleOutcome {
        let Some(f) = self.figure(index) else {
            return BattleOutcome::None;
        };
        // Mode 0 "off" (ours; AUTO-DEF, owner 2026-11-24): the setting takes away only what it
        // adds - the chase and the battle AI's cast - never the engine's own idle check. A mode-0
        // avatar or hero fights where it stands: it answers an enemy inside its own blow's reach
        // and never leaves its place for one outside it. That is the original's stand-ground
        // (T-001: all seven of the hero's own starts were against an adjacent enemy, the enemies
        // 2-3 cells off were left alone; COMBAT-01-33). Before, the early return here made a
        // mode-0 figure neither start nor answer anything, so the owner's hero stood still and was
        // killed by an orc beside it.
        let stand_ground = self.auto_mode(f) == Some(0);
        // Hold position and the aggressive follower (H10, H11; ours, `stance.rs`).
        let hold = f.hold;
        let aggressive = f.master != 0 && f.role == crate::stance::FollowerRole::Aggressive;
        // A calm figure forgets the retreats it saw (0x0075AECF -> 0x007633A0, AI-01-20).
        if !f.has_flag(figure_flags::GOT_AGGRO | figure_flags::RETREATING) {
            // ... and the post it would walk back to (O5-27): no fight is pending.
            self.hunt_origin.remove(&index);
            if let Some(f) = self.figure_mut(index) {
                f.retreat_count = 0;
            }
        }
        let Some(f) = self.figure(index) else {
            return BattleOutcome::None;
        };
        if is_fighting(f.job.id) {
            // The check scores afresh at every blow's end and every step of a chase (jobs 39 and 40
            // carry CHECK_BATTLE), then the decision asks whether to fall back (0x0075BB20 ->
            // 0x00762726).
            let (best, list) = self.battle_choose(index);
            if !hold && best.choice().is_some() && self.retreat_check(index) {
                return BattleOutcome::Retreat;
            }
            let Some(f) = self.figure(index) else {
                return BattleOutcome::None;
            };
            let hitting = f.job.id == JobId::HIT_TARGET && f.job.target.kind == 1;
            let enemy = f.job.target.index;
            let hunting = f.job.id == JobId::HUNT_TARGET && f.job.target.kind == 1;
            let hunted = f.job.target.index;
            let cell = f.cell;
            let (blow_min, blow_max) = blow_reach(f);
            let hunting_kind = if f.job.action_type == crate::figure::RANGED_ACTION {
                AttackKind::Ranged
            } else {
                AttackKind::Melee
            };
            let shot = self.ranged_reach(f);
            let leash_max = self.action_max(f, hunting_kind);
            if hitting || hunting {
                match best.choice() {
                    // A spell was the cheaper action.
                    Some(Action::Cast(cast))
                        if self.may_cast_there(index, &cast, list.may_hunt)
                            && self.order_ai_cast(index, cast) =>
                    {
                        return BattleOutcome::Cast(cast.target);
                    }
                    // Another enemy is the cheaper one, or the one it hits left the blow's band
                    // (job 40 has no handler of its own to follow it with, FIG-JOB-56).
                    Some(Action::Weapon(target, kind)) => {
                        let reached = self.pick_in_reach(index, target, kind);
                        let turns = target != enemy || (hitting && !reached);
                        // Hold position never moves, and the avatar only where its setting chases.
                        let follows = !hold
                            && (self
                                .figure(index)
                                .is_some_and(|f| f.job.task != crate::figure::KIND_AVATAR)
                                || self.setting_chase(index, target));
                        if turns && (reached || follows) {
                            return self.take_up(index, best, list.may_hunt);
                        }
                    }
                    _ => {}
                }
            }
            // A hunter still checks its leash at every step (0x0075BB20), whatever its owner: an
            // owned chase ends at the same 40 cells as a monster's (COMBAT-01-40 item 5).
            if hunting {
                if let Some(t) = self.figure(hunted) {
                    // Nobody hunts a VIP (see `hit_target`; draft, RTS-01-17).
                    if t.has_flag(figure_flags::VIP) {
                        self.stand_down(index);
                        return BattleOutcome::StandDown;
                    }
                    // Out of the action's band: the blow is the adjacent cell, the shot the
                    // weapon's own reach (0x0075B550).
                    let far = match hunting_kind {
                        AttackKind::Melee => {
                            out_of_reach(distance_squared(cell, t.cell), blow_min, blow_max) != 0
                        }
                        AttackKind::Ranged => shot.is_some_and(|(min, max)| {
                            self.out_of_ranged_reach(cell, t.cell, min, max)
                        }),
                    };
                    if far && !self.within_leash(index, t.cell, leash_max) {
                        self.stand_down(index);
                        return BattleOutcome::StandDown;
                    }
                }
            }
            return BattleOutcome::None;
        }
        if self.ai.enabled
            && self.figure(index).is_some_and(|f| f.owner == 0)
            && self.flee_check(index)
        {
            return BattleOutcome::None;
        }
        let (best, list) = self.battle_choose(index);
        let may_hunt = list.may_hunt;
        let Some(action) = best.choice() else {
            // No enemy candidate at all: the stone scan runs here and only here (RTS-01-118: the
            // engine's gate is an empty `Enemies.iLength`, so a held stone and a figure fight never
            // compete in one check). The scan's own gate list is in
            // [`World::battle_pick_monument`]. A stand-ground figure (mode 0) skips it: attacking
            // the stone walks the figure to it (ours, PARITY "Auto-attack").
            let mut defences_only = self
                .figure(index)
                .is_some_and(|f| f.ai_flags & crate::ai::ai_flags::SCOUT != 0);
            if !stand_ground && list.enemies.is_empty() && self.scans_stones(index) {
                let stone = self.stone_choice(index);
                // A stone the scan kept in THIS check closes the building pass below to the
                // defence kinds of 0x006C71B0. Nothing carries over to the next check: the
                // reset 0x007631C9 clears the store's type, id and cell (0x0075E390 with
                // this+0x12A00 at instructions 0x0076333C..0x0076334F), so +0x12A01 is 0 at
                // the start of every figure's check (RTS-01-118).
                defences_only |= stone.is_some();
                // A tower or wall that costs less than the stone replaces it.
                let stone = stone.filter(|&(_, cost)| {
                    self.building_choice(index, true)
                        .is_none_or(|(_, building)| building >= u64::from(cost))
                });
                if let Some((object, _)) = stone {
                    if self.walks_to_attack(index, JobId::WALK_TO_ATTACK_MONUMENT, object) {
                        return BattleOutcome::None;
                    }
                    if self.order_attack_monument_auto(index, object) {
                        if let Some(f) = self.figure_mut(index) {
                            f.flags |= figure_flags::GOT_AGGRO;
                            f.job.flags |= job_flags::RUN_MODE;
                            f.flags &= !figure_flags::REDO;
                        }
                        return BattleOutcome::AttackMonument(object);
                    }
                }
            }
            // RACE-01-10 bit 5: no enemy figure to fight, but a melee figure of a race whose Flags
            // carries the bit attacks a perceived enemy building (the battle check's second scan,
            // the `EnemyBuilding` pass). Job 141 walks to it and blows it (COMBAT-01-14). A
            // stand-ground figure (mode 0) never walks at one.
            if !stand_ground {
                if let Some((building, _)) = self.building_choice(index, defences_only) {
                    if self.walks_to_attack(index, JobId::WALK_TO_ATTACK_BUILDING, building) {
                        return BattleOutcome::None;
                    }
                    if self.order_attack_building_auto(index, building) {
                        // The entry claim (0x006DEA40) is made by the order itself.
                        if let Some(f) = self.figure_mut(index) {
                            f.flags |= figure_flags::GOT_AGGRO;
                            f.job.flags |= job_flags::RUN_MODE;
                            f.flags &= !figure_flags::REDO;
                        }
                        return BattleOutcome::AttackBuilding(building);
                    }
                }
            }
            // Enemies there are, but walled in: the group's targets are given up and the figure
            // stays where it is, ready (0x0075AECF: `+0x3F44` set, not the avatar -> 0x007642D2).
            if best.no_way
                && self.figure(index).is_some_and(|f| {
                    f.has_flag(figure_flags::GOT_AGGRO) && f.job.task != crate::figure::KIND_AVATAR
                })
            {
                self.give_up_targets(index);
                return BattleOutcome::None;
            }
            // Nothing to fight: the stand-down (0x0075AECF's last branch -> 0x007607A7; the walk
            // home is FIG-JOB-T5's). It runs for every figure that fought, an owned one too -
            // 0x006F471A has no ownership test: a lone figure with a base point walks home; a
            // figure with a master or a formation, an untargetable one and a fighting
            // manual-target one dispatch. A calm figure is left alone. (COMBAT-01-40 item 6:
            // before, an owned figure only calmed down in place and our `hunt_origin` walked it
            // back; the engine's memory is the base point, which is now the walk home for every
            // kind but the rune hero's own post.)
            if let Some(f) = self.figure(index) {
                if f.has_flag(figure_flags::GOT_AGGRO) {
                    // The battle check's no-valid-action arm (0x0075AECF): when the search found
                    // no valid action and the checker is not the avatar (`bMainChar`, kind 10),
                    // the group give-up (0x007642D2) is called instead of one figure's stand-down.
                    // The engine runs no clan or life test here, and its body clears no fight: it
                    // raises GOT_AGGRO on the checker (0x00700590) and zeroes the action-target
                    // byte of the checker and of every live friend in its sight (0x006B68B0).
                    // Only the checker's fight ends (the search found no action; our stand-down is
                    // its model), and the friends keep theirs - no rule reads the byte (AI-01-30).
                    let avatar = f.job.task == crate::figure::KIND_AVATAR;
                    if !avatar {
                        self.give_up_targets(index);
                    }
                    self.stand_down(index);
                    // The avatar that chased a shooter (ours) goes back to the cell it was drawn
                    // from, unless the player has given it an order meanwhile.
                    if let Some(base) = self.avatar_chase_base.take() {
                        let back = self.figure(index).is_some_and(|f| {
                            f.job.task == crate::figure::KIND_AVATAR
                                && f.manual.is_none()
                                && f.cell != base
                        });
                        if back {
                            self.order_walk_near(index, base, true);
                        }
                    }
                    // A rune hero that its own check sent after an enemy goes back to its post
                    // the same way (ours, O5-27), unless it was ordered meanwhile or follows a
                    // master (whose idle walks it back). Kind 9 only: every other figure's walk
                    // home is the engine's base point (COMBAT-01-40 item 6).
                    if let Some(base) = self.hunt_origin.remove(&index) {
                        let back = self.figure(index).is_some_and(|f| {
                            f.manual.is_none()
                                && f.master == 0
                                && f.cell != base
                                && !f.has_flag(figure_flags::DEAD)
                        });
                        if back {
                            self.order_walk_near(index, base, true);
                        }
                    }
                    return BattleOutcome::StandDown;
                }
            }
            if let Some(f) = self.figure_mut(index) {
                if f.has_flag(figure_flags::RETREATING) {
                    f.flags &= !(figure_flags::GOT_AGGRO | figure_flags::RETREATING);
                }
            }
            return BattleOutcome::None;
        };
        if !hold && self.retreat_check(index) {
            return BattleOutcome::Retreat;
        }
        // A spell was the cheapest action: cast it, walking into its range only where the figure may
        // move; what cannot be cast after all leaves the check without an action.
        let (target, kind) = match action {
            Action::Weapon(target, kind) => (target, kind),
            Action::Cast(cast) => {
                if self.may_cast_there(index, &cast, may_hunt) {
                    if self.order_ai_cast(index, cast) {
                        return BattleOutcome::Cast(cast.target);
                    }
                } else if !hold {
                    self.stand_down(index);
                    return BattleOutcome::StandDown;
                }
                return BattleOutcome::None;
            }
        };
        // The engine's out-of-reach arm has one more test here, the group give-up (0x007642D2): the
        // friends' summed **maximum** life below 55 % of what they have lost (0x0075E3D8). The loss
        // is that same maximum less the life left, so the test never holds and no pack ever gives
        // up for its wounds; nothing is built for it (AI-01-30).
        let (Some(me), Some(t)) = (self.figure(index), self.figure(target)) else {
            return BattleOutcome::None;
        };
        let (mine, theirs) = (me.cell, t.cell);
        let in_reach = self.pick_in_reach(index, target, kind);
        // The may-move word of the decision's out-of-reach arm (0x0075BB20; COMBAT-01-40 item 1):
        // it is per figure, not per kind - [`World::may_move`]. The patrol job flag 0x100 is not
        // modelled (our patrol is a stance route, row 5); `+0x4EFC` (`bNoAggroAttack`) only
        // refuses the position-target clause, which a figure target never reaches (row 6).
        let tower = me.flags & NOT_TARGETABLE != 0;
        let task = me.job.task;
        let may_move = self.may_move(index, may_hunt);
        // The avatar's own setting (ours, owner 2026-11-20; PARITY "Auto-attack"): with
        // `AvatarAutoAttack` on (1 attack, 2 attack and cast) the idle avatar goes after an enemy
        // that hit it from out of reach, within the chase limit; with 0 it stands as the engine's
        // does (`0x0075BB20` -> `0x007607A7`, COMBAT-01-33). Hold position and a player's order
        // (a manual order is not an idle check) are untouched.
        let is_avatar = task == crate::figure::KIND_AVATAR;
        let ordered = me.manual.is_some();
        // The chase the setting adds is one rule for both ends of a fight (see
        // [`World::setting_chase`]): the idle check starts it and job 40's cycle end re-starts it.
        let avatar_chase = self.setting_chase(index, target);
        let leash_max = self.action_max(me, kind);
        if is_avatar && ordered {
            // A player's order ends the chase: nothing to walk back to.
            self.avatar_chase_base = None;
        }
        let outcome = if in_reach {
            BattleOutcome::Attack(target)
        } else if hold {
            // Hold position never moves to fight.
            return BattleOutcome::None;
        } else if stand_ground {
            // Mode 0 keeps the figure where it stands (ours): no walk after the enemy, neither
            // the engine's chase nor our own. In reach it blew above; out of reach it stands as
            // the engine's avatar does (0x0075BB20 -> 0x007607A7, COMBAT-01-33).
            return BattleOutcome::None;
        } else if avatar_chase || aggressive {
            // Ours (PARITY "Auto-attack" and the follower roles H10/H11): a setting's chase and an
            // explicit Aggressive role run beyond the engine's may-move word. `FollowerRole::Auto`
            // is the engine's path and never reaches this arm.
            BattleOutcome::Hunt(target)
        } else if !may_move || is_avatar || tower {
            // The engine's two exclusions (bMainChar `+0x3F2C`, bTower `+0x3F3C`) and the gate:
            // stand down instead of standing still (0x007607A7).
            self.stand_down(index);
            return BattleOutcome::StandDown;
        } else if self.within_leash(index, theirs, leash_max) {
            BattleOutcome::Hunt(target)
        } else {
            // Beyond the 40 cells: the same stand-down, which walks it back to its base point.
            self.stand_down(index);
            return BattleOutcome::StandDown;
        };
        if avatar_chase && matches!(outcome, BattleOutcome::Hunt(_)) {
            self.mark_avatar_chase_base(index, mine);
        }
        // A standing rune hero drawn out by its own check remembers its post (O5-27, ours).
        if matches!(outcome, BattleOutcome::Hunt(_))
            && task == crate::heroes::KIND_HERO
            && !ordered
            && self.figure(index).is_some_and(|f| f.master == 0)
        {
            self.hunt_origin.entry(index).or_insert(mine);
        }
        if ordered {
            self.hunt_origin.remove(&index);
        }
        match (outcome, kind) {
            (BattleOutcome::Attack(t), AttackKind::Melee) => self.begin_auto_attack(index, t),
            (BattleOutcome::Attack(t), AttackKind::Ranged) => self.begin_ranged(index, t),
            (BattleOutcome::Hunt(t), AttackKind::Melee) => self.begin_auto_hunt(index, t, theirs),
            (BattleOutcome::Hunt(t), AttackKind::Ranged) => {
                self.begin_auto_hunt_ranged(index, t, theirs)
            }
            _ => {}
        }
        // The fight start's one point of hate (0x0075A930's tail: `add_hate(fig, target, 1)`,
        // gated on `bWarrior`). A chase start writes it already ([`World::begin_auto_hunt`]); the
        // **blow** start did not, and that is what made the avatar's own fight forget its target:
        // the blow writes the target's table, not the avatar's, so the avatar held no entry for the
        // enemy it was on and the cycle end's pick had nothing to keep (the regression sweep's
        // "avatar does not chase an autoattacked target", round 29). A warrior's engine fight has a
        // hate word from this write and the may-move gate is what ends it, so the write is made for
        // the figures the engine's gate admits.
        if avatar_chase && matches!(outcome, BattleOutcome::Attack(_)) {
            if let Some(f) = self.figure_mut(index) {
                crate::combat::add_hate(f, target, 1);
            }
        }
        if let Some(f) = self.figure_mut(index) {
            // The first fight marks the base point of every non-tower figure that has none, and
            // only the fight start writes it (0x006FA35B from both starters, 0x006F4475 and
            // 0x006F4916: record +4 empty, the figure targetable, the job flags at +0x20D
            // without bit 4 - the MANUAL_HIT_TARGET flag). COMBAT-01-40 item 6: before, only a
            // monster's was marked, so an owned warrior's chase had no bound and its walk home
            // no memory.
            if f.destination == Cell::default()
                && f.flags & NOT_TARGETABLE == 0
                && f.job.flags & job_flags::MANUAL_HIT_TARGET == 0
            {
                f.destination = mine;
            }
            f.flags |= figure_flags::GOT_AGGRO;
            // The jobs the AI hands out run (0x006F08B0).
            f.job.flags |= job_flags::RUN_MODE;
            // The handler of the new job runs in this very pass; no second round is wanted.
            f.flags &= !figure_flags::REDO;
        }
        outcome
    }

    /// Whether the figure is already on its way to blow the building or stone `target`. Such a walk
    /// is checked at every step; giving it the same start again would hold it on its cell (the
    /// engine's start takes the walk's step in the same pass, 0x006F4916; ours in the next).
    fn walks_to_attack(&self, index: u16, job: JobId, target: u16) -> bool {
        self.figure(index)
            .is_some_and(|f| f.job.id == job && f.job.target.index == target)
    }

    /// Whether `target` stands inside the band of the weapon action `kind` (0x0075B550).
    fn pick_in_reach(&self, index: u16, target: u16, kind: AttackKind) -> bool {
        let (Some(me), Some(t)) = (self.figure(index), self.figure(target)) else {
            return false;
        };
        match kind {
            AttackKind::Melee => in_blow_reach(me, distance_squared(me.cell, t.cell)),
            AttackKind::Ranged => self
                .ranged_reach(me)
                .is_some_and(|(min, max)| !self.out_of_ranged_reach(me.cell, t.cell, min, max)),
        }
    }

    /// Whether the check may cast `cast`: its aim is inside the spell's range, or the figure may
    /// walk there - the same may-move word and the same leash as for a weapon (0x0075BB20), with the
    /// avatar's setting and the aggressive follower (ours) let through as they are there.
    fn may_cast_there(&self, index: u16, cast: &crate::spells::ai::AiCast, may_hunt: bool) -> bool {
        let (Some(me), Some(row)) = (self.figure(index), self.handlers.spells.row(cast.spell))
        else {
            return false;
        };
        if cast.target == index && cast.at.is_none() {
            return true;
        }
        let Some(aim) = cast.at.or_else(|| self.figure(cast.target).map(|t| t.cell)) else {
            return false;
        };
        if out_of_reach(
            distance_squared(me.cell, aim),
            u32::from(row.min_range),
            u32::from(row.max_range),
        ) == 0
        {
            return true;
        }
        let aggressive = me.master != 0 && me.role == crate::stance::FollowerRole::Aggressive;
        !me.hold
            && (aggressive
                || self.setting_chase(index, cast.target)
                || (self.may_move(index, may_hunt)
                    && self.within_leash(index, aim, u32::from(row.max_range))))
    }

    /// The chosen action's maximum reach, the engine's `+0x3EFE` (COMBAT-01-40 item 4): the 40-cell
    /// leash of `0x0075BB20` counts `dist + max - 1`, and a blow's own test takes the distance
    /// alone (`d < 40`, 0x00679E30 for the action types 10000 and 0x2711), so a blow passes 1.
    fn action_max(&self, f: &Figure, kind: AttackKind) -> u32 {
        match kind {
            AttackKind::Melee => 1,
            AttackKind::Ranged => self.ranged_reach(f).map_or(1, |(_, max)| max.max(1)),
        }
    }

    /// The battle AI's live friends of `index` (the area scan's friend list, +0x5C / +0xFFC): every
    /// live, friendly figure within the checker's sight that is not hidden from enemies, as its
    /// slot. The give-up's target clear reads this list ([`World::give_up_targets`], AI-01-30).
    fn friends_in_sight(&self, index: u16) -> Vec<u16> {
        let Some(me) = self.figure(index) else {
            return Vec::new();
        };
        let vis = self
            .battle
            .as_ref()
            .map_or(0, |r| u32::from(r.vis_range(me.race, self.daylight())));
        if vis == 0 {
            return Vec::new();
        }
        let cell = me.cell;
        self.figures()
            .filter(|(other, f)| {
                *other != index
                    && !f.is_free()
                    && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
                    && heuristic(cell, f.cell) <= vis
                    && !self.hidden_from_enemies(*other)
                    && self.friends(me, f)
            })
            .map(|(other, _)| other)
            .collect()
    }

    /// The give-up's body (0x007642D2) at its two call sites that can be reached, the check without
    /// a valid action (0x0075AECF) and the VIP refusal (0x0075A930): its writes are
    /// the action-target byte of the checker and of every live friend in its sight (0x006B68B0,
    /// record +0x1A6, [`World::clear_action_target`]) and GOT_AGGRO on the checker (0x00700590).
    /// No rule reads the byte (AI-01-30), and the call site's own outcome decides the checker, so
    /// clearing the bytes is all the body contributes in our model. Its last call (0x006F48F0) is
    /// a job change with job 0x8C (AI-01-30). The engine runs no clan, class or life test here.
    pub(crate) fn give_up_targets(&mut self, index: u16) {
        self.clear_action_target(index);
        for other in self.friends_in_sight(index) {
            self.clear_action_target(other);
        }
    }

    /// Zero a figure's action-target byte (record +0x1A6, writer 0x006B68B0): what the clan alarm
    /// (battle AI slots 3 and 5, 0x006CB27C / 0x006CB474) and the group give-up (0x007642D2) do.
    /// No rule reads the byte (AI-01-30, [`Figure::target_byte`]).
    pub(crate) fn clear_action_target(&mut self, index: u16) {
        if let Some(f) = self.figure_mut(index) {
            f.target_byte = 0;
        }
    }

    /// Whether a figure that may move may run after an enemy standing at `there` (0x0075BB20):
    /// the enemy's distance from the figure's base point (record +4, its own cell when it has
    /// none, 0x006FDCF0/0x006E3920), plus the chosen action's maximum reach (`action_max`, the
    /// engine's `+0x3EFE`) less one, is under 40. The engine tests a **blow** with the distance
    /// alone (0x00679E30) and every other action with its own reach added, so a shot gets its
    /// band's maximum (COMBAT-01-40 item 4).
    pub fn within_leash(&self, index: u16, there: Cell, action_max: u32) -> bool {
        let Some(f) = self.figure(index) else {
            return false;
        };
        let base = if f.destination == Cell::default() {
            f.cell
        } else {
            f.destination
        };
        heuristic(base, there) + action_max.max(1) - 1 < self.rules.chase_limit
    }

    /// Give up the fight (0x007607A7 -> 0x006F471A): the aggro flags go, then the way back
    /// (0x006F471A, r42 mech-units): an untargetable figure and a figure with a master or a
    /// formation go to job 3 (the dispatch, [`World::dispatch_routine`]); a lone figure with a
    /// base point and no manual-hit-target order walks (job 6, running) to a free cell within
    /// `rand(0..=15)` rings of it (the ring bound is a per-figure draw, 0x006CF130(0, 0xF)); the
    /// avatar never walks home, and neither does a figure whose current job carries
    /// MANUAL_HIT_TARGET — a fighting one (40, 74, 140) dispatches instead. The stand-down ends
    /// by clearing the job's MANUAL_HIT_TARGET bit (0x006AE8D0 with 4).
    pub fn stand_down(&mut self, index: u16) {
        let Some(f) = self.figure(index) else {
            return;
        };
        let base = f.destination;
        let cell = f.cell;
        let manual = f.job.flags & job_flags::MANUAL_HIT_TARGET != 0;
        let fighting = matches!(
            f.job.id,
            JobId::HIT_TARGET | JobId::HIT_TARGET_RANGE2 | JobId::CHECK_BATTLE_SLEEP
        );
        let untargetable = f.flags & NOT_TARGETABLE != 0;
        let kind = f.job.task;
        let (master, formation) = (f.master, f.formation);
        if let Some(f) = self.figure_mut(index) {
            f.flags &= !(figure_flags::GOT_AGGRO | figure_flags::RETREATING);
        }
        if untargetable {
            self.dispatch_routine(index);
        } else if kind != crate::figure::KIND_AVATAR && base != Cell::default() && !manual {
            if master != 0 || formation != 0 {
                // A follower or a formation member goes back to its routine (the engine's group
                // branch: the base point is cleared and job 3 dispatches).
                if let Some(f) = self.figure_mut(index) {
                    f.destination = Cell::default();
                }
                self.dispatch_routine(index);
            } else {
                let rings = self.rng.draw(15);
                let home = if base == cell {
                    base
                } else {
                    self.nudge(index, base, rings)
                };
                if home != Cell::default() {
                    self.clear_route(index);
                    let dwell_left = self.figure(index).map_or(0, |f| f.countdown);
                    if let Some(f) = self.figure_mut(index) {
                        f.job.id = JobId::WALK_TO_BASE_POINT;
                        f.job.flags = job_flags::RUN_MODE;
                        f.job.walking_mode = 1;
                        f.job.pathing_mode = 1;
                        f.job.walk_to = (home.x, home.y);
                        f.job.target = crate::job::JobTarget::default();
                        f.path_code = crate::direction::PathCode::default();
                        f.countdown = dwell_left;
                        // The step time starts afresh (T-001 ticks 7136, 8063).
                        f.countdown_carry = 0;
                    }
                }
            }
        } else if fighting {
            // The avatar, or a manual-target fighter without a base point: stop and dispatch.
            if let Some(f) = self.figure_mut(index) {
                f.destination = Cell::default();
            }
            self.dispatch_routine(index);
        }
        if let Some(f) = self.figure_mut(index) {
            f.job.flags &= !job_flags::MANUAL_HIT_TARGET;
        }
    }

    /// Job 3's entry (0x006F0EF0's new-job-3 arm runs Eng_Figure_JobDispatch 0x006DF980): the
    /// figure never keeps job 3 — the dispatcher re-enters its routine job by kind, 42
    /// WarriorNothing for a hero, the avatar, a unit **and a merchant** (kind 17 falls through the
    /// nested kind tests into the same job-42 tail), 1 Nothing for a worker (kind 2), 106 PetIdle
    /// for a pet (kind 12) and 142 WarTowerIdle for a tower crew (kind 28). A kind the dispatcher
    /// has no arm for keeps its job (0x006DF980 jumps straight to the flag tail) — ours has no
    /// such kind in a campaign (every placed or spawnable figure carries 9..=12, 17 or 28), so the
    /// fallback stays our job 1 for a bare fixture figure and is recorded as the lead's open item
    /// (SCRIPT-01-B2). The tail clears the round-hit/death-blow/force-job job bits (0x314) and the
    /// left-hand and swap figure flags (0x4040000).
    pub(crate) fn dispatch_routine(&mut self, index: u16) {
        use crate::figure::{KIND_HERO, KIND_PET, KIND_UNIT};
        use crate::rts::task;
        let Some(kind) = self.figure(index).map(|f| f.job.task) else {
            return;
        };
        let routine = match kind {
            task::WAR_TOWER => JobId::WAR_TOWER_IDLE,
            KIND_PET => JobId::PET_IDLE,
            // 0x006DF980: kinds 9, 10, 11 and 17 all leave through 0x006E2180(f, 0x2A).
            KIND_HERO..=KIND_UNIT | crate::figure::KIND_MERCHANT => JobId::WARRIOR_NOTHING,
            _ => JobId::NOTHING,
        };
        if routine == JobId::WARRIOR_NOTHING {
            self.clear_route(index);
            self.set_idle(index, crate::handlers::IdleExit::Finished);
            return;
        }
        let dwell = self.jobs.dwell(routine);
        self.clear_route(index);
        if let Some(f) = self.figure_mut(index) {
            f.job.id = routine;
            f.job.walking_mode = 0;
            f.job.pathing_mode = 1;
            f.job.target = crate::job::JobTarget::default();
            f.job.flags &= !(job_flags::MANUAL_HIT_TARGET | job_flags::ATTACK_ANYTHING | 0x314);
            enter_job_flags(f, routine);
            f.flags &= !(crate::figure::figure_flags::HIT_LEFT_HAND_NEXT
                | crate::figure::figure_flags::IS_SWAPPING);
            f.countdown = dwell;
            f.anim_length = dwell;
            f.anim_carry = 0;
            f.path_code = crate::direction::PathCode::default();
            f.manual = None;
        }
    }

    /// Start hunting `target` without an order (the battle check, or a staggered monster turning
    /// on its attacker): job 39 aimed at the cell it stands on. The chase start also adds one
    /// point of hate for the target (0x0075A930's tail, 0x006B6AE0: the hunter keeps a thread on
    /// its target after the aggro has cooled; the engine's four extra gate words at AI +0x12A14,
    /// +0x12A18, +0x3F38 and +0x3F40 are not decoded — draft).
    pub fn begin_auto_hunt(&mut self, index: u16, target: u16, cell: Cell) {
        self.start_hunt(index, cell);
        if let Some(f) = self.figure_mut(index) {
            f.job.target = crate::job::JobTarget {
                kind: 1,
                index: target,
                x: 0,
                y: 0,
            };
            crate::combat::add_hate(f, target, 1);
        }
    }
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
    use crate::combat::record_attack;
    use crate::figure::HateEntry;
    use crate::handlers::{GameEvent, ResistContext, RollSource, SwingContext, SwingRoll};
    use crate::job::JobTable;
    use crate::map::MapGrid;
    use crate::rng::GameRng;
    use crate::world::GridPlanner;

    const PLAYER: u8 = 1;
    const BEAST: u8 = 2;

    /// Two factions that hate each other: players (faction 1) and beasts (faction 2).
    fn rules() -> BattleRules {
        let row = |faction| RaceBattle {
            faction,
            vis_day: 20,
            vis_night: 8,
            hear_range: 3,
            aggro_range: 50,
            ..RaceBattle::default()
        };
        BattleRules::from_rows(
            &[(PLAYER, row(1)), (BEAST, row(2)), (0, row(1))],
            &[
                ((1, 2), -100),
                ((2, 1), -100),
                ((1, 1), 100),
                ((2, 2), 100),
                ((0, 2), -100),
                ((2, 0), -100),
            ],
        )
    }

    /// r68: a spell's summon (master set, FOLLOW clear) is read by its master's race in
    /// `hostile` (0x006DA2C0): a beast-race pet of a player's figure is no enemy of it, and an
    /// enemy of the beasts; with FOLLOW set (a plain follower) its own race decides again.
    /// Base: `hostile` read the pet's own race, so the pet and its caster were enemies.
    #[test]
    fn hostile_reads_a_summons_masters_race() {
        let rules = rules();
        let caster = figure(1, PLAYER, 10, 10);
        let mut pet = figure(1, BEAST, 11, 10);
        pet.master = 5;
        let wild = figure(0, BEAST, 14, 10);
        let lookup = |m: u16| (m == 5).then_some(PLAYER);
        let clans = |o: u16| u8::try_from(o).unwrap_or(u8::MAX);
        assert!(
            !rules.hostile(&pet, &caster, lookup, clans),
            "the pet spares its caster"
        );
        assert!(
            !rules.hostile(&caster, &pet, lookup, clans),
            "the caster spares its pet"
        );
        assert!(
            rules.hostile(&pet, &wild, lookup, clans),
            "the pet's enemy is the caster's"
        );
        // A master that is gone leaves the pet its own race.
        assert!(
            !rules.hostile(&pet, &wild, |_| None, clans),
            "beast and beast are friends"
        );
        pet.flags |= figure_flags::FOLLOW;
        assert!(
            rules.hostile(&pet, &caster, lookup, clans),
            "a follower (FOLLOW set) keeps its own race"
        );
    }

    fn figure(owner: u16, race: u8, x: u16, y: u16) -> Figure {
        let mut f = Figure {
            owner,
            race,
            cell: Cell::new(x, y),
            ..Figure::default()
        };
        f.stats.life.base = 100;
        // A fighting unit's weapon block carries the band the attack validator's shared preamble
        // reads (0x006B3050; RTS-01-123), as every real unit's does.
        f.melee.min_range = 1;
        f.melee.max_range = 1;
        f.job.id = JobId::WARRIOR_NOTHING;
        f.job.flags = job_flags::CHECK_BATTLE;
        f
    }

    fn world() -> World {
        let jobs =
            JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500), (JobId::HIT_TARGET, 1300)]);
        let mut world = World::new(MapGrid::flat(64), jobs);
        world.set_battle_rules(rules());
        world
    }

    /// SCRIPT-01-103b: job 3's entry runs the engine's kind dispatcher (0x006DF980),
    /// and each kind leaves in its own routine job: 42 for a hero, the avatar, a unit **and a
    /// merchant** (kind 17 falls through the nested tests into the job-42 tail), 1 for a worker,
    /// 106 for a pet, 142 for a tower crew. Only a kind with no arm keeps its job.
    #[test]
    fn job_three_dispatches_the_routine_job_by_kind() {
        use crate::figure::{KIND_AVATAR, KIND_HERO, KIND_MERCHANT, KIND_PET, KIND_UNIT};
        let arms: [(u8, JobId); 6] = [
            (KIND_HERO, JobId::WARRIOR_NOTHING),
            (KIND_AVATAR, JobId::WARRIOR_NOTHING),
            (KIND_UNIT, JobId::WARRIOR_NOTHING),
            (KIND_MERCHANT, JobId::WARRIOR_NOTHING),
            (crate::rts::task::WORKER, JobId::NOTHING),
            (crate::rts::task::WAR_TOWER, JobId::WAR_TOWER_IDLE),
        ];
        for (kind, expected) in arms {
            let mut w = world();
            let mut f = figure(1, 0, 10, 10);
            f.job.task = kind;
            // A job 3 in force, as HoldPosition and the give-up leave it.
            f.job.id = JobId(3);
            w.insert(1, f);
            w.dispatch_routine(1);
            assert_eq!(
                w.figure(1).unwrap().job.id,
                expected,
                "kind {kind} leaves job 3 for its routine job"
            );
            assert_ne!(
                w.figure(1).unwrap().job.id,
                JobId(3),
                "job 3 has no handler"
            );
        }
        // The pet is its own arm (job 106), not the worker's.
        let mut w = world();
        let mut f = figure(1, 0, 10, 10);
        f.job.task = KIND_PET;
        f.job.id = JobId(3);
        w.insert(1, f);
        w.dispatch_routine(1);
        assert_eq!(w.figure(1).unwrap().job.id, JobId::PET_IDLE);
    }

    fn engage(victim: &mut Figure, victim_index: u16, attacker: u16) {
        record_attack(
            victim,
            victim_index,
            attacker,
            10,
            &crate::rules::Rules::default(),
        );
    }

    /// march46 (owner 2026-12-09): a plain move order (job 38, walking mode 1) is not interrupted
    /// by the battle check: the avatar and a hero walk past a hostile at short range, also when
    /// the hostile hit them on the way, and arrive at the goal without a fight job in between.
    #[test]
    fn a_direct_move_order_walks_past_a_hostile_without_a_fight_job() {
        for (kind, mode) in [
            (crate::figure::KIND_AVATAR, 0u8),
            (crate::figure::KIND_AVATAR, 1),
            (crate::figure::KIND_AVATAR, 2),
            (crate::heroes::KIND_HERO, 0),
            (crate::heroes::KIND_HERO, 2),
        ] {
            for hit in [false, true] {
                let jobs = JobTable::from_millis(&[
                    (JobId::WARRIOR_NOTHING, 500),
                    (JobId::HIT_TARGET, 1300),
                    (JobId::GOTO, 100),
                    (JobId::HUNT_TARGET, 100),
                ]);
                let mut w = World::new(MapGrid::flat(64), jobs);
                w.set_battle_rules(rules());
                w.set_auto_attack(mode, 2);
                w.set_avatar_chase(true);
                let mut me = figure(1, PLAYER, 10, 20);
                me.job.task = kind;
                if hit {
                    engage(&mut me, 9, 5);
                }
                w.insert(9, me);
                // ai225: beside the walker's first cell. A hostile behind the walker that has to
                // chase a moving target walks its stored plan to the end first (0x00722180,
                // T-001: a figure in reach with a stored plan steps on) and a diagonal step is
                // slower than the target's straight one, so the old spot (13,22) never brought
                // it to a goal cell at its handler tick; the rule this test protects - the
                // walker does not fight - is unchanged.
                let mut beast = figure(0, BEAST, 11, 21);
                beast.job.task = crate::figure::KIND_UNIT;
                engage(&mut beast, 5, 9);
                w.insert(5, beast);
                w.start_idle(9);
                assert!(w.issue(
                    9,
                    crate::orders::Order::Walk {
                        to: Cell::new(34, 20),
                        run: true
                    },
                    crate::orders::OrderMode::Now,
                ));
                let mut planner = crate::world::GridPlanner;
                let mut fought = None;
                let mut enemy_fought = false;
                for tick in 0..4000 {
                    w.step(&mut planner);
                    enemy_fought |= w.figure(5).unwrap().job.id == JobId::HIT_TARGET;
                    let f = w.figure(9).unwrap();
                    if matches!(
                        f.job.id,
                        JobId::HIT_TARGET | JobId::HUNT_TARGET | JobId::HIT_TARGET_RANGE2
                    ) && fought.is_none()
                    {
                        fought = Some((tick, f.cell, f.job.id));
                    }
                    if f.cell == Cell::new(34, 20) {
                        break;
                    }
                }
                assert!(
                    enemy_fought,
                    "kind {kind} mode {mode} hit {hit}: the hostile did go at the walker"
                );
                assert_eq!(
                    fought, None,
                    "kind {kind} mode {mode} hit {hit}: a fight job began on the walk"
                );
                assert_eq!(
                    w.figure(9).unwrap().cell,
                    Cell::new(34, 20),
                    "kind {kind} mode {mode} hit {hit}: arrived"
                );
            }
        }
    }

    /// march46: a player's walk order cancels the post the figure's own fight would walk it back
    /// to (the order's cancel empties the base point, 0x006FA3CE, INPUT-01-02/SCRIPT-01-B3).
    /// Ours kept two of them past it - the avatar's chase base and a hero's `hunt_origin` - and
    /// the idle check at the walk's end sent the figure **back** to the cell the fight began on,
    /// so the march ended where the player had not sent it.
    #[test]
    fn a_move_order_cancels_the_walk_back_to_the_fights_post() {
        for kind in [crate::figure::KIND_AVATAR, crate::heroes::KIND_HERO] {
            let jobs = JobTable::from_millis(&[
                (JobId::WARRIOR_NOTHING, 500),
                (JobId::HIT_TARGET, 1300),
                (JobId::GOTO, 100),
                (JobId::HUNT_TARGET, 100),
            ]);
            let mut w = World::new(MapGrid::flat(64), jobs);
            w.set_battle_rules(rules());
            w.set_auto_attack(2, 2);
            w.set_avatar_chase(true);
            let mut me = figure(1, PLAYER, 20, 20);
            me.job.task = kind;
            engage(&mut me, 9, 5);
            w.insert(9, me);
            w.insert(5, figure(0, BEAST, 28, 20));
            // The check draws the figure out of its place after the enemy ...
            assert!(matches!(w.battle_check(9), BattleOutcome::Hunt(5)));
            assert!(
                w.avatar_chase_base.is_some() || w.hunt_origin.contains_key(&9),
                "kind {kind}: the fight remembered its post"
            );
            // ... the enemy is gone and the player orders a walk elsewhere.
            w.figure_mut(5).unwrap().flags |= figure_flags::DEAD;
            w.forget_enemy(5);
            assert!(w.issue(
                9,
                crate::orders::Order::Walk {
                    to: Cell::new(20, 30),
                    run: true
                },
                crate::orders::OrderMode::Now,
            ));
            assert!(
                w.avatar_chase_base.is_none() && !w.hunt_origin.contains_key(&9),
                "kind {kind}: the order cancelled the post"
            );
            let mut planner = crate::world::GridPlanner;
            for _ in 0..4000 {
                w.step(&mut planner);
            }
            assert_eq!(
                w.figure(9).unwrap().cell,
                Cell::new(20, 30),
                "kind {kind}: it stayed where it was sent"
            );
        }
    }

    /// fix47: the cancel empties the ordered figure's own post (0x006FA3CE). A free game's
    /// computer seat has an avatar of its own (kind 10) that its seat walks about; an order to it
    /// must leave the player's avatar's chase base alone, or that avatar measures its chase limit
    /// from wherever it has got to (the free game's wave test: no wave left after march46).
    #[test]
    fn an_order_to_another_avatar_keeps_the_chasers_base() {
        let jobs = JobTable::from_millis(&[
            (JobId::WARRIOR_NOTHING, 500),
            (JobId::HIT_TARGET, 1300),
            (JobId::GOTO, 100),
            (JobId::HUNT_TARGET, 100),
        ]);
        let mut w = World::new(MapGrid::flat(64), jobs);
        w.set_battle_rules(rules());
        w.set_auto_attack(2, 2);
        w.set_avatar_chase(true);
        let mut me = figure(1, PLAYER, 20, 20);
        me.job.task = crate::figure::KIND_AVATAR;
        engage(&mut me, 9, 5);
        w.insert(9, me);
        w.insert(5, figure(0, BEAST, 28, 20));
        let mut seat = figure(2, PLAYER, 40, 40);
        seat.job.task = crate::figure::KIND_AVATAR;
        w.insert(7, seat);
        assert!(matches!(w.battle_check(9), BattleOutcome::Hunt(5)));
        assert_eq!(w.avatar_chase_base, Some(Cell::new(20, 20)));
        assert!(w.issue(
            7,
            crate::orders::Order::Walk {
                to: Cell::new(50, 40),
                run: true
            },
            crate::orders::OrderMode::Now,
        ));
        assert_eq!(
            w.avatar_chase_base,
            Some(Cell::new(20, 20)),
            "the other avatar's walk kept the chaser's base"
        );
        assert!(w.issue(
            9,
            crate::orders::Order::Walk {
                to: Cell::new(20, 30),
                run: true
            },
            crate::orders::OrderMode::Now,
        ));
        assert_eq!(w.avatar_chase_base, None, "the chaser's own walk ends it");
    }

    /// FIG-JOB-T12: the pass in which the battle hook decides a retreat gives the figure exactly
    /// one step and leaves that step's time armed. Base: the decision (job 38 with REDO) was
    /// followed by a second round in the same pass, which walked a second step - two cells in one
    /// tick - or, for a one-cell way back, arrived at once and replaced the step's time with the
    /// idle dwell, so a standing figure's cell ran a whole cell ahead of what was drawn.
    #[test]
    fn the_hook_that_decides_a_retreat_takes_one_step_and_keeps_its_time() {
        let mut w = world();
        let row = |faction| RaceBattle {
            faction,
            vis_day: 20,
            vis_night: 8,
            hear_range: 3,
            aggro_range: 50,
            retreat_on_damage: 101,
            retreat_follow: 101,
            ..RaceBattle::default()
        };
        w.set_battle_rules(BattleRules::from_rows(
            &[(PLAYER, row(1)), (BEAST, row(2)), (0, row(1))],
            &[
                ((1, 2), -100),
                ((2, 1), -100),
                ((0, 2), -100),
                ((2, 0), -100),
            ],
        ));
        w.jobs = JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500), (JobId::GOTO, 790)]);
        let mut unit = figure(1, PLAYER, 20, 20);
        unit.job.task = crate::figure::KIND_UNIT;
        unit.stats.life.used = 95;
        unit.countdown = 1;
        w.insert(9, unit);
        w.insert(5, figure(0, BEAST, 22, 20));
        // The last look stored the enemy (0x007635D3; figure 9's turn).
        w.tick = 9;
        w.sight_pass();
        w.tick = 50;
        w.step_figure(9, &mut crate::world::GridPlanner);
        let f = w.figure(9).unwrap();
        assert_eq!(
            f.job.id,
            JobId::GOTO,
            "the retreat is under way (before: a second round arrived at once, idle 42)"
        );
        assert!(f.has_flag(figure_flags::RETREATING));
        let moved = f.cell.x.abs_diff(20).max(f.cell.y.abs_diff(20));
        assert_eq!(moved, 1, "one step in the deciding pass, not two");
        assert!(f.countdown > 1, "the step's time is armed: {}", f.countdown);
        assert_eq!(f.countdown, f.anim_length);
    }

    #[test]
    fn a_players_unit_fights_a_visible_enemy_it_was_not_hit_by() {
        // The owner's finding: a unit beside a hostile figure stood still until it was hit. The
        // area scan (0x0075E491) makes it a candidate; in reach it starts the blow.
        let mut w = world();
        let mut unit = figure(1, PLAYER, 20, 20);
        unit.job.task = crate::figure::KIND_UNIT;
        w.insert(9, unit);
        w.insert(5, figure(0, BEAST, 21, 20));
        // The last look stored the enemy beside it (0x007635D3).
        w.tick = 9;
        w.sight_pass();
        assert_eq!(w.battle_check(9), BattleOutcome::Attack(5));
        // The avatar is left as T-001 measured it: no start on sight.
        let mut hero = figure(1, PLAYER, 20, 20);
        hero.job.task = crate::figure::KIND_AVATAR;
        w.insert(9, hero);
        assert_eq!(w.battle_check(9), BattleOutcome::None);
        // The app's hero carries no kind 10 in its job record; the avatar shape
        // (`experience::is_avatar`: no unit row, race 0) is the mark that keeps it out of the
        // scan. Without it the hero auto-attacked every enemy it saw (r47 triage, ranged_hero).
        let mut shaped = figure(1, 0, 20, 20);
        shaped.job.task = 0;
        w.insert(9, shaped);
        assert_eq!(w.battle_check(9), BattleOutcome::None);
    }

    /// Owner 2026-11-15 (docs/PARITY.md "Auto-attack") and owner 2026-11-24 (AUTO-DEF): "off"
    /// takes away what the setting adds - the chase and the cast - not the engine's idle check.
    /// A mode-0 figure stands its ground: it answers an enemy in its own blow's reach (T-001: all
    /// seven of the hero's own starts were against an adjacent enemy) and starts nothing beyond it.
    #[test]
    fn the_auto_attack_mode_off_stands_its_ground() {
        let mut w = world();
        // A hero beside a visible enemy: every mode starts the blow.
        w.insert(5, figure(0, BEAST, 21, 20));
        let fresh_hero = || {
            let mut hero = figure(1, PLAYER, 20, 20);
            hero.job.task = crate::heroes::KIND_HERO;
            hero
        };
        for mode in [2u8, 1, 0] {
            w.insert(9, fresh_hero());
            // The last look stored the visible enemy (0x007635D3).
            w.tick = 9;
            w.sight_pass();
            w.set_auto_attack(1, mode);
            assert_eq!(
                w.battle_check(9),
                BattleOutcome::Attack(5),
                "hero mode {mode} answers an enemy in reach"
            );
        }
        // The avatar answers an enemy engaged with it in reach in every mode too.
        let fresh_avatar = || {
            let mut avatar = figure(1, PLAYER, 20, 20);
            avatar.job.task = crate::figure::KIND_AVATAR;
            engage(&mut avatar, 9, 5);
            avatar
        };
        for mode in [2u8, 1, 0] {
            w.insert(9, fresh_avatar());
            w.set_auto_attack(mode, 2);
            assert_eq!(
                w.battle_check(9),
                BattleOutcome::Attack(5),
                "avatar mode {mode} answers an enemy in reach"
            );
        }
    }

    /// AUTO-DEF (owner 2026-11-24): the two halves of each setting value, on a figure that was
    /// **hit** by an enemy out of reach (the hate entry a blow writes, COMBAT-01-03/-07) and on
    /// one with an enemy in reach. The avatar and the rune hero answer in reach in every mode;
    /// out of reach only modes 1 and 2 go after the shooter (ours, `World::avatar_chase` / the
    /// rune hero's 0x007607A7 run) - mode 0 stands where it is (0x0075BB20 -> 0x007607A7).
    #[test]
    fn a_stand_ground_avatar_and_hero_answer_in_reach_and_never_go_after_a_shooter() {
        for kind in [crate::figure::KIND_AVATAR, crate::heroes::KIND_HERO] {
            let run = |mode: u8, attacker: Cell| {
                let mut w = world();
                w.set_auto_attack(mode, mode);
                w.set_avatar_chase(mode >= 1);
                let mut f = figure(1, PLAYER, 20, 20);
                f.job.task = kind;
                engage(&mut f, 9, 5);
                w.insert(9, f);
                // A melee enemy (reach 1) beside it, or a shooter 8 cells off.
                let mut beast = figure(0, BEAST, attacker.x, attacker.y);
                beast.melee = crate::figure::Weapon {
                    min_damage: 5,
                    max_damage: 9,
                    min_range: 1,
                    max_range: 1,
                    speed: 100,
                    ..Default::default()
                };
                w.insert(5, beast);
                w.battle_check(9)
            };
            let adjacent = Cell::new(21, 20);
            let far = Cell::new(28, 20);
            // A melee attacker in reach: every setting value blows it.
            for mode in [0u8, 1, 2] {
                assert_eq!(
                    run(mode, adjacent),
                    BattleOutcome::Attack(5),
                    "kind {kind} mode {mode}: the attacker in reach is answered"
                );
            }
            // A shooter out of reach: mode 0 stands, 1 and 2 go after it.
            assert_eq!(
                run(0, far),
                BattleOutcome::None,
                "kind {kind} mode 0 stands under fire from out of reach"
            );
            for mode in [1u8, 2] {
                assert_eq!(
                    run(mode, far),
                    BattleOutcome::Hunt(5),
                    "kind {kind} mode {mode} runs at the shooter"
                );
            }
        }
    }

    /// AI-01-30: a hurt clanless pack fights on. The engine's give-up asks for the friends' summed
    /// **maximum** life below 55 % of the life they have lost (0x0075BB20, the sums 0x0075E3D8),
    /// which no group can meet. In reach the checker blows, in a running fight it stays, out of
    /// reach it hunts, however little its friends have left.
    ///
    /// Retired openly: `a_clanless_group_that_is_outnumbered_gives_up` and
    /// `the_give_up_is_closed_to_a_unit_class_above_thirty`. Both pinned a reading that took the
    /// field at `+0x129E8` for the friends' **current** life; its writer adds 0x006B2970, the
    /// maximum. The rule they protected does not exist in the original.
    #[test]
    fn a_hurt_clanless_pack_fights_on() {
        // Clanless beasts (owner 0, record clan 0, race 2 - friendly to each other), the two
        // friends with 1 life of 100.
        let pack = |enemy_x: u16, fighting: bool| {
            let mut w = world();
            let mut me = figure(0, BEAST, 20, 20);
            me.job.task = crate::figure::KIND_UNIT;
            me.melee = crate::figure::Weapon {
                min_damage: 5,
                max_damage: 9,
                min_range: 1,
                max_range: 1,
                speed: 100,
                ..Default::default()
            };
            me.flags |= figure_flags::AGGROED;
            me.hate[0] = HateEntry {
                figure: 5,
                aggro: 12_000,
                hate: 100,
            };
            if fighting {
                me.flags |= figure_flags::GOT_AGGRO;
                me.job.id = JobId::HIT_TARGET;
                me.job.target.kind = 1;
                me.job.target.index = 5;
            }
            w.insert(9, me);
            w.insert(5, figure(0, PLAYER, enemy_x, 20));
            for (slot, x) in [(7u16, 22u16), (8, 24)] {
                let mut friend = figure(0, BEAST, x, 21);
                friend.stats.life.set_used(99);
                friend.flags |= figure_flags::GOT_AGGRO;
                w.insert(slot, friend);
            }
            w
        };
        let friends_fight = |w: &World| {
            [7u16, 8].iter().all(|&i| {
                w.figure(i)
                    .is_some_and(|f| f.has_flag(figure_flags::GOT_AGGRO))
            })
        };
        let mut w = pack(21, false);
        assert_eq!(w.battle_check(9), BattleOutcome::Attack(5), "in reach");
        assert!(friends_fight(&w));
        let mut w = pack(21, true);
        w.battle_check(9);
        assert_eq!(
            w.figure(9).map(|f| f.job.id),
            Some(JobId::HIT_TARGET),
            "a running fight goes on"
        );
        assert!(friends_fight(&w));
        let mut w = pack(26, false);
        assert_eq!(w.battle_check(9), BattleOutcome::Hunt(5), "out of reach");
        assert!(friends_fight(&w));
    }

    /// The VIP refusal's give-up (0x0075A930 -> 0x007642D2): a figure whose fight's target became
    /// a VIP loses its action-target byte and falls idle; the friends of its sight lose the byte
    /// too and keep fighting - the body (0x007642D2) clears no fight of theirs (AI-01-30; its
    /// other write, GOT_AGGRO on the checker, is left by the idle). Base: the whole group stood
    /// down, which walked a player's figure home across owners (round-23 fix019).
    #[test]
    fn a_clanless_figure_at_a_vip_drops_only_its_own_fight() {
        let build = || {
            let mut w = world();
            let mut me = figure(0, BEAST, 20, 20);
            me.melee = crate::figure::Weapon {
                min_damage: 5,
                max_damage: 9,
                min_range: 1,
                max_range: 1,
                speed: 100,
                ..Default::default()
            };
            me.job.id = JobId::HIT_TARGET;
            me.job.target.kind = 1;
            me.job.target.index = 5;
            me.flags |= figure_flags::GOT_AGGRO;
            me.hate[0] = HateEntry {
                figure: 5,
                aggro: 12_000,
                hate: 100,
            };
            w.insert(9, me);
            let mut vip = figure(0, PLAYER, 21, 20);
            vip.flags |= figure_flags::VIP;
            w.insert(5, vip);
            for (slot, x) in [(7u16, 22u16), (8, 24)] {
                let mut friend = figure(0, BEAST, x, 20);
                friend.job.id = JobId::HIT_TARGET;
                friend.job.target.kind = 1;
                friend.job.target.index = 5;
                friend.flags |= figure_flags::GOT_AGGRO;
                friend.target_byte = 3;
                w.insert(slot, friend);
            }
            w
        };
        // The fight was no manual order (the flag is clear): the give-up is called.
        let mut w = build();
        w.hit_target(9);
        for slot in [7u16, 8, 9] {
            let f = w.figure(slot).unwrap();
            assert_eq!(f.target_byte, 0, "figure {slot}'s action-target byte");
            assert!(
                f.has_flag(figure_flags::GOT_AGGRO),
                "figure {slot} kept its fight flag"
            );
        }
        // The checker alone drops its fight (job 42, the idle); its friends keep theirs.
        assert_eq!(w.figure(9).unwrap().job.id, JobId::WARRIOR_NOTHING);
        for slot in [7u16, 8] {
            assert_eq!(
                w.figure(slot).unwrap().job.id,
                JobId::HIT_TARGET,
                "figure {slot}'s fight"
            );
        }
        // A manual order at a VIP still fights it (0x0075A930's own flag gate): the give-up and
        // the idle are the auto fight's.
        let mut w = build();
        w.figure_mut(9).unwrap().job.flags |= job_flags::MANUAL_HIT_TARGET;
        w.hit_target(9);
        assert_eq!(w.figure(9).unwrap().job.id, JobId::HIT_TARGET);
        assert!(w.figure(9).unwrap().has_flag(figure_flags::GOT_AGGRO));
    }

    /// The battle check's no-valid-action arm (0x0075AECF): when the search finds nothing and the
    /// figure is not the avatar, the group give-up's body (0x007642D2) runs: the checker's and its
    /// friends' action-target bytes go to 0, the checker stands down, and the friends keep their
    /// fights (the engine's body clears no fight of theirs; no rule reads the byte, AI-01-30).
    /// Base: the friends of its sight dropped their fights too (round-23 fix019).
    #[test]
    fn a_failed_check_clears_targets_and_keeps_the_friends_fighting() {
        let mut w = world();
        let mut me = figure(0, BEAST, 20, 20);
        me.flags |= figure_flags::GOT_AGGRO;
        me.target_byte = 4;
        w.insert(9, me);
        for (slot, x) in [(7u16, 22u16), (8, 24)] {
            let mut friend = figure(0, BEAST, x, 20);
            friend.job.id = JobId::HIT_TARGET;
            friend.job.target.kind = 1;
            friend.job.target.index = 5;
            friend.flags |= figure_flags::GOT_AGGRO;
            friend.target_byte = 2;
            w.insert(slot, friend);
        }
        // The fight's target is gone (slot 5 is empty), so the search has no valid action.
        assert_eq!(w.battle_pick(9), None, "no valid action");
        assert_eq!(w.battle_check(9), BattleOutcome::StandDown);
        for slot in [7u16, 8, 9] {
            let f = w.figure(slot).unwrap();
            assert_eq!(f.target_byte, 0, "figure {slot}'s action-target byte");
        }
        assert!(
            !w.figure(9).unwrap().has_flag(figure_flags::GOT_AGGRO),
            "the checker stands down"
        );
        for slot in [7u16, 8] {
            let f = w.figure(slot).unwrap();
            assert!(
                f.has_flag(figure_flags::GOT_AGGRO),
                "figure {slot} kept its fight flag"
            );
            assert_eq!(f.job.id, JobId::HIT_TARGET, "figure {slot}'s fight");
        }
        // The avatar is left out of this give-up (bMainChar, 0x0075AECF): it stands down alone.
        let mut w = world();
        let mut avatar = figure(0, BEAST, 20, 20);
        avatar.job.task = crate::figure::KIND_AVATAR;
        avatar.flags |= figure_flags::GOT_AGGRO;
        w.insert(9, avatar);
        let mut friend = figure(0, BEAST, 22, 20);
        friend.job.id = JobId::HIT_TARGET;
        friend.job.target.kind = 1;
        friend.job.target.index = 5;
        friend.flags |= figure_flags::GOT_AGGRO;
        w.insert(7, friend);
        assert_eq!(w.battle_check(9), BattleOutcome::StandDown);
        assert!(
            w.figure(7).unwrap().has_flag(figure_flags::GOT_AGGRO),
            "the avatar's check does not call its group off"
        );
    }

    /// The blow's reach is the melee weapon block's band (0x006B3050/0x0075E0D4), not a constant:
    /// a spear (range 1..2) strikes the second cell, a sword (1..1) has to stand beside.
    #[test]
    fn the_blow_reaches_as_far_as_the_weapon_block_allows() {
        let mut spear = figure(0, BEAST, 20, 20);
        spear.melee.min_range = 1;
        spear.melee.max_range = 2;
        assert_eq!(blow_reach(&spear), (1, 2));
        assert!(in_blow_reach(&spear, 4), "the second cell");
        assert!(!in_blow_reach(&spear, 8), "the third");
        let mut w = world();
        engage(&mut spear, 5, 9);
        w.insert(5, spear);
        w.insert(9, figure(1, PLAYER, 22, 20));
        assert_eq!(w.battle_check(5), BattleOutcome::Attack(9));
        // A 1..1 block reaches only the neighbours: the same distance is a hunt.
        let mut wolf = figure(0, BEAST, 20, 20);
        wolf.job.task = crate::figure::KIND_UNIT;
        engage(&mut wolf, 5, 9);
        w.insert(5, wolf);
        assert_eq!(w.battle_check(5), BattleOutcome::Hunt(9));
    }

    #[test]
    fn an_attack_order_writes_the_weapons_reach_and_stops_at_it() {
        let mut w = world();
        let mut spear = figure(1, PLAYER, 20, 20);
        spear.melee.min_range = 1;
        spear.melee.max_range = 2;
        w.insert(9, spear);
        w.insert(5, figure(0, BEAST, 26, 20));
        w.order_attack(9, 5);
        let mut planner = crate::world::GridPlanner;
        for _ in 0..40 {
            w.step(&mut planner);
            if w.figure(9).unwrap().job.id == JobId::HIT_TARGET {
                break;
            }
        }
        let me = w.figure(9).unwrap();
        assert_eq!(me.job.id, JobId::HIT_TARGET);
        assert_eq!((me.range_min, me.range_max), (1, 2));
        let target = w.figure(5).unwrap().cell;
        assert_eq!(
            crate::battle::out_of_reach(
                distance_squared(me.cell, target),
                me.melee.min_range.into(),
                me.melee.max_range.into()
            ),
            0,
            "it stopped inside the spear's band at {:?} vs {target:?}",
            me.cell
        );
        assert!(
            distance_squared(me.cell, target) > 2,
            "two cells away, not adjacent"
        );
    }

    /// FIG-JOB-56: a chase that cannot walk any further **ends the job**. The walk handler's
    /// no-way arm (0x007693A0) calls 0x006F0EF0 with its `3` sentinel, which is no job id but the
    /// base dispatch 0x006DF980: a fighter (task 9, 0xA, 0xB, 0x11) lands in job 42, no candidate
    /// is scored and no fight starts on that tick. The re-pick is the ordinary battle check at job
    /// 42's countdown, with the check's own score.
    ///
    /// Retired openly: `a_chase_that_cannot_reach_its_target_fights_another_in_reach` and
    /// `a_failed_chase_chases_the_enemy_at_the_smaller_gap` asserted our r47 model (FIG-JOB-54), in
    /// which `World::walk_failed` re-ran the retarget scan 0x0075EDA1 on the failure tick and
    /// started the new enemy at once. The engine has no such rule for figures: 0x0075EDA1 walks
    /// the map's **specials** (RTS-01-118), so the model is gone.
    #[test]
    fn a_failed_chase_does_not_switch_on_the_failure_tick() {
        let mut w = world();
        let mut me = figure(0, BEAST, 20, 20);
        me.job.task = crate::figure::KIND_UNIT;
        me.flags |= figure_flags::AGGROED;
        me.hate[0] = HateEntry {
            figure: 5,
            aggro: crate::rules::Rules::default().provoked_aggro,
            hate: 5000,
        };
        me.hate[1] = HateEntry {
            figure: 6,
            aggro: crate::rules::Rules::default().provoked_aggro,
            hate: 100,
        };
        me.job.id = JobId::HUNT_TARGET;
        me.job.flags = job_flags::CHECK_BATTLE | job_flags::RUN_MODE;
        me.job.target = crate::job::JobTarget {
            kind: 1,
            index: 5,
            x: 40,
            y: 40,
        };
        w.insert(9, me);
        w.insert(5, figure(0, BEAST, 40, 40));
        w.insert(6, figure(1, PLAYER, 21, 20));
        // The walk to figure 5 has no way: the job ends, nothing is scored, no target is left.
        w.walk_failed(9);
        let f = w.figure(9).unwrap();
        assert_eq!(
            f.job.id,
            JobId::WARRIOR_NOTHING,
            "the chase ends in the idle"
        );
        assert_eq!(f.job.target.index, 0, "without a target");
        assert!(
            f.has_flag(figure_flags::NO_WAY_TO_TARGET),
            "the no-way flag"
        );
        // The next check starts the second enemy: it stands in reach and scores cheaper than the
        // far one, so the ordinary score takes it.
        assert_eq!(w.battle_check(9), BattleOutcome::Attack(6));
        let f = w.figure(9).unwrap();
        assert_eq!(f.job.id, JobId::HIT_TARGET);
        assert_eq!(f.job.target.index, 6);
    }

    /// FIG-JOB-56: a target that leaves the blow's band is **chased again**, not dropped. The
    /// cycle end's decision (0x0075BB20 -> 0x006F4916) sends the figure after it while it may move
    /// and the target stands inside the 40-cell leash; the check's own score keeps the target (its
    /// rank is doubled in the compare).
    #[test]
    fn a_target_out_of_the_band_is_chased_again() {
        let mut w = world();
        let mut me = figure(0, BEAST, 20, 20);
        me.job.task = crate::figure::KIND_UNIT;
        me.flags |= figure_flags::AGGROED;
        me.hate[0] = HateEntry {
            figure: 5,
            aggro: crate::rules::Rules::default().provoked_aggro,
            hate: 5000,
        };
        me.job.id = JobId::HIT_TARGET;
        me.job.flags = job_flags::CHECK_BATTLE | job_flags::RUN_MODE;
        me.job.target = crate::job::JobTarget {
            kind: 1,
            index: 5,
            x: 24,
            y: 20,
        };
        w.insert(9, me);
        w.insert(5, figure(1, PLAYER, 24, 20));
        // Four cells away: out of the blow's 1..1 band, far inside the leash.
        w.hit_target(9);
        let f = w.figure(9).unwrap();
        assert_eq!(f.job.id, JobId::HUNT_TARGET, "a chase, not the idle");
        assert_eq!(f.job.target.index, 5, "at the enemy it was on");
        assert_eq!(f.job.walk_to, (24, 20));
    }

    /// FIG-JOB-56: beyond the 40-cell leash the decision stands the figure down (0x007607A7 ->
    /// 0x006F471A): GOT_AGGRO goes, the target is dropped and a figure with a post walks home.
    #[test]
    fn a_target_beyond_the_leash_stands_down() {
        let mut w = world();
        let mut me = figure(0, BEAST, 20, 20);
        me.job.task = crate::figure::KIND_UNIT;
        me.flags |= figure_flags::AGGROED;
        me.destination = Cell::new(20, 20);
        me.hate[0] = HateEntry {
            figure: 5,
            aggro: crate::rules::Rules::default().provoked_aggro,
            hate: 5000,
        };
        me.job.id = JobId::HIT_TARGET;
        me.job.flags = job_flags::CHECK_BATTLE | job_flags::RUN_MODE;
        me.job.target = crate::job::JobTarget {
            kind: 1,
            index: 5,
            x: 60,
            y: 20,
        };
        w.insert(9, me);
        w.insert(5, figure(1, PLAYER, 60, 20));
        // Forty cells from the post, the blow's reach added: the leash is `dist + max - 1 < 40`.
        w.hit_target(9);
        let f = w.figure(9).unwrap();
        assert!(
            !f.has_flag(figure_flags::GOT_AGGRO),
            "the fight is given up"
        );
        assert_eq!(f.job.id, JobId::WALK_TO_BASE_POINT, "it goes home");
        assert_eq!(f.job.walk_to, (20, 20));
        assert_eq!(f.job.target.index, 0, "the target is dropped");
    }

    /// The engine's stickiness (0x0075E982): two enemies at the same gap tie, and the target the
    /// figure is on keeps the rank doubling, so the check's ordinary score names it again and the
    /// figure chases it (FIG-JOB-56) instead of switching. The r47 test read the retarget scan
    /// 0x0075EDA1, which the engine runs over the map's specials; the check is the right source.
    #[test]
    fn a_retarget_tie_keeps_the_enemy_the_figure_is_on() {
        let mut w = world();
        let mut me = figure(0, BEAST, 20, 20);
        me.job.task = crate::figure::KIND_UNIT;
        me.flags |= figure_flags::AGGROED;
        me.hate[0] = HateEntry {
            figure: 5,
            aggro: crate::rules::Rules::default().provoked_aggro,
            hate: 5000,
        };
        me.hate[1] = HateEntry {
            figure: 6,
            aggro: crate::rules::Rules::default().provoked_aggro,
            hate: 9000,
        };
        me.job.id = JobId::HIT_TARGET;
        me.job.flags = job_flags::CHECK_BATTLE | job_flags::RUN_MODE;
        me.job.target = crate::job::JobTarget {
            kind: 1,
            index: 5,
            x: 23,
            y: 20,
        };
        w.insert(9, me);
        w.insert(5, figure(1, PLAYER, 23, 20));
        w.insert(6, figure(1, PLAYER, 20, 23));
        assert_eq!(
            w.battle_pick(9),
            Some(5),
            "the current target's doubled rank keeps it on a tie"
        );
        w.hit_target(9);
        let f = w.figure(9).unwrap();
        assert_eq!(f.job.id, JobId::HUNT_TARGET, "the chase goes on");
        assert_eq!(f.job.target.index, 5, "the other enemy is no switch");
    }

    #[test]
    fn a_blow_whose_target_stepped_out_of_reach_turns_on_another() {
        let mut w = world();
        let mut me = figure(0, BEAST, 20, 20);
        me.flags |= figure_flags::AGGROED;
        me.hate[0] = HateEntry {
            figure: 5,
            aggro: crate::rules::Rules::default().provoked_aggro,
            hate: 5000,
        };
        me.hate[1] = HateEntry {
            figure: 6,
            aggro: crate::rules::Rules::default().provoked_aggro,
            hate: 100,
        };
        me.job.id = JobId::HIT_TARGET;
        me.job.target = crate::job::JobTarget {
            kind: 1,
            index: 5,
            x: 25,
            y: 20,
        };
        w.insert(9, me);
        w.insert(5, figure(1, PLAYER, 25, 20));
        w.insert(6, figure(1, PLAYER, 21, 20));
        // The cycle end finds figure 5 five cells off and figure 6 beside it.
        w.hit_target(9);
        let f = w.figure(9).unwrap();
        assert_eq!(f.job.id, JobId::HIT_TARGET);
        assert_eq!(f.job.target.index, 6);
    }

    /// The owner's 2026-11-24 finding ("enemies disengage from fights very easily (they break off
    /// and walk away)"): a neutral monster that has engaged a player's figure keeps the fight
    /// under the engine's keep rules (COMBAT-01-31: only the small-group give-up 0x007642D2, the
    /// retreat 0x00762726, the VIP refusal and the lost target end one). A target that steps out
    /// of the blow's band is followed (job 39); the monster walks home only when the target is
    /// beyond the engine's 40-cell leash from its post (0x0075BB20, FIG-JOB-T5).
    #[test]
    fn an_enemy_follows_its_target_out_of_reach_and_leaves_only_at_the_leash() {
        let mut w = world();
        let mut wolf = figure(0, BEAST, 20, 20);
        wolf.job.task = crate::figure::KIND_UNIT;
        engage(&mut wolf, 5, 9);
        w.insert(5, wolf);
        w.insert(9, figure(1, PLAYER, 21, 20));
        // Beside it: the blow, and the fight marks the post.
        assert_eq!(w.battle_check(5), BattleOutcome::Attack(9));
        assert_eq!(
            w.figure(5).unwrap().destination,
            Cell::new(20, 20),
            "the post is where the fight started"
        );
        // The target steps three cells off: the cycle end's decision (FIG-JOB-56, 0x0075BB20)
        // sends the monster after it - a fight is not given up for a step, and no walk home
        // starts. (Before FIG-JOB-56 the cycle end idled and the next check started the chase;
        // the rule is the same, the start is the cycle end's.)
        w.figure_mut(9).unwrap().cell = Cell::new(24, 20);
        w.hit_target(5);
        assert_ne!(
            w.figure(5).unwrap().job.id,
            JobId::WALK_TO_BASE_POINT,
            "it must not break off when the target steps out of its band"
        );
        let f = w.figure(5).unwrap();
        assert_eq!(
            (f.job.id, f.job.target.index),
            (JobId::HUNT_TARGET, 9),
            "the chase goes on"
        );
        // 42 cells from the post is beyond the leash (40, the blow's reach added): now it leaves,
        // and only now.
        w.figure_mut(9).unwrap().cell = Cell::new(62, 20);
        assert_eq!(w.battle_check(5), BattleOutcome::StandDown);
        let f = w.figure(5).unwrap();
        assert_eq!(f.job.id, JobId::WALK_TO_BASE_POINT);
        assert_eq!(f.job.walk_to, (20, 20));
    }

    #[test]
    fn a_monster_hit_by_a_player_runs_at_it_and_strikes_when_close() {
        let mut w = world();
        let mut wolf = figure(0, BEAST, 20, 20);
        // A map monster is a warrior (the engine's creation kind 11, FIG-STAT-T5); only a
        // warrior may move (0x005C1510, COMBAT-01-40).
        wolf.job.task = crate::figure::KIND_UNIT;
        engage(&mut wolf, 5, 9);
        w.insert(5, wolf);
        w.insert(9, figure(1, PLAYER, 24, 20));
        assert_eq!(w.battle_check(5), BattleOutcome::Hunt(9));
        let f = w.figure(5).unwrap();
        assert_eq!(f.job.id, JobId::HUNT_TARGET);
        assert_eq!(f.job.target.index, 9);
        assert_eq!(f.job.flags, 0xE0, "WAR | CHECK_BATTLE | RUN");

        let mut w = world();
        let mut wolf = figure(0, BEAST, 20, 20);
        engage(&mut wolf, 5, 9);
        w.insert(5, wolf);
        w.insert(9, figure(1, PLAYER, 21, 21));
        assert_eq!(w.battle_check(5), BattleOutcome::Attack(9));
        assert_eq!(w.figure(5).unwrap().job.id, JobId::HIT_TARGET);
        assert_eq!(w.figure(5).unwrap().job.flags, 0xA0, "CHECK_BATTLE | RUN");
    }

    /// A neutral that fought and finds no enemy any more returns to where it stood (0x0075AECF's
    /// last branch -> 0x007607A7 -> 0x006F471A); a figure with a master (the AI's followers carry
    /// their leader as master, AI-01-09) is handed back to the routine instead.
    #[test]
    fn a_neutral_walks_back_to_its_post_after_the_fight_and_a_group_figure_goes_idle() {
        for (leader, walks_home) in [(0u16, true), (3, false)] {
            let mut w = world();
            let mut guard = figure(0, BEAST, 20, 20);
            guard.master = leader;
            engage(&mut guard, 5, 9);
            w.insert(5, guard);
            w.insert(9, figure(1, PLAYER, 21, 21));
            assert_eq!(w.battle_check(5), BattleOutcome::Attack(9));
            assert_eq!(
                w.figure(5).unwrap().destination,
                Cell::new(20, 20),
                "the post"
            );
            // The fight carried it two cells off; the enemy dies.
            w.figure_mut(5).unwrap().cell = Cell::new(22, 20);
            w.figure_mut(9).unwrap().flags |= figure_flags::DEAD;
            w.figure_mut(5).unwrap().job.id = JobId::WARRIOR_NOTHING;
            w.figure_mut(5).unwrap().job.flags = job_flags::CHECK_BATTLE;
            assert_eq!(w.battle_check(5), BattleOutcome::StandDown);
            let f = w.figure(5).unwrap();
            assert!(!f.has_flag(figure_flags::GOT_AGGRO));
            if walks_home {
                assert_eq!(f.job.id, JobId::WALK_TO_BASE_POINT);
                assert_eq!(f.job.walk_to, (20, 20));
            } else {
                assert_ne!(f.job.id, JobId::WALK_TO_BASE_POINT);
                assert_eq!(f.destination, Cell::default(), "the base point is dropped");
            }
        }
    }

    /// A player's figure whose kind is no warrior (0, a civilian task) keeps its place: the
    /// may-move word is 0 (0x005C1510's `bWarrior` gate, kinds 9..=12), so out of reach the
    /// decision stands it down (0x0075BB20 -> 0x007607A7) - before, ours left it at `None` in
    /// whatever job it held; in reach it still blows.
    #[test]
    fn a_kind_zero_figure_stands_down_and_blows_in_reach() {
        let mut w = world();
        let mut hero = figure(1, PLAYER, 20, 20);
        engage(&mut hero, 9, 5);
        w.insert(9, hero);
        w.insert(5, figure(0, BEAST, 25, 20));
        assert_eq!(w.battle_check(9), BattleOutcome::StandDown, "no warrior");
        w.insert(5, figure(0, BEAST, 21, 20));
        assert_eq!(w.battle_check(9), BattleOutcome::Attack(5));
    }

    /// An owned warrior with a hate entry chases: kind 11 is one of the engine's warriors, so the
    /// may-hunt word its own table sets lets it walk (0x0075BB20; COMBAT-01-40 item 1). The chase
    /// marks its base point and adds one point of hate (0x0075A930's tail).
    #[test]
    fn a_warrior_with_a_hate_entry_chases_beyond_its_reach() {
        let mut w = world();
        let mut unit = figure(1, PLAYER, 20, 20);
        unit.job.task = crate::figure::KIND_UNIT;
        engage(&mut unit, 9, 5);
        w.insert(9, unit);
        w.insert(5, figure(0, BEAST, 25, 20));
        assert_eq!(w.battle_check(9), BattleOutcome::Hunt(5));
        let f = w.figure(9).unwrap();
        assert_eq!(f.job.id, JobId::HUNT_TARGET, "job 39");
        assert_eq!(f.job.target.index, 5);
        assert_eq!(
            f.destination,
            Cell::new(20, 20),
            "the chase marks the base point"
        );
        assert_eq!(
            f.hate[0].hate, 1101,
            "the chase's one point of hate (1100 + 1)"
        );
    }

    /// The may-move word is per figure, not per kind (0x0075BB20, COMBAT-01-40): every warrior
    /// (kinds 9..=12, `bWarrior` 0x005C1510) with a hate entry chases an enemy out of reach, and
    /// the two exclusions are the avatar (`bMainChar`, kind 10, 0x00679DA0) and a tower. A figure
    /// of no warrior kind does not move, but stands down instead of staying in its old job.
    /// T-001's avatar never chased there, which is this exclusion.
    #[test]
    fn every_warrior_with_a_hate_entry_chases_and_the_avatar_stands() {
        let run = |kind: u8, provoked: bool| {
            let mut w = world();
            // Mode 0's stand-ground (ours) would answer before the gate: the avatar's own
            // setting is not what this test reads.
            w.set_auto_attack(1, 2);
            let mut f = figure(1, PLAYER, 20, 20);
            f.job.task = kind;
            if provoked {
                engage(&mut f, 9, 5);
            }
            w.insert(9, f);
            w.insert(5, figure(0, BEAST, 28, 20));
            // The last look stored the enemy it sees (0x007635D3; figure 9's turn).
            w.tick = 9;
            w.sight_pass();
            (w.battle_check(9), w)
        };
        for kind in [crate::heroes::KIND_HERO, 11, 12] {
            let (out, w) = run(kind, true);
            assert_eq!(out, BattleOutcome::Hunt(5), "kind {kind} chases");
            assert_eq!(
                w.figure(9).map(|f| f.job.id),
                Some(JobId::HUNT_TARGET),
                "kind {kind} runs (job 39)"
            );
            assert_eq!(
                w.figure(9).map(|f| f.hate[0].hate),
                Some(1101),
                "kind {kind}: the chase's one point of hate (1100 + 1)"
            );
        }
        for kind in [crate::figure::KIND_AVATAR, 2, 0] {
            let (out, w) = run(kind, true);
            assert_eq!(out, BattleOutcome::StandDown, "kind {kind} stands down");
            assert_ne!(w.figure(9).map(|f| f.job.id), Some(JobId::HUNT_TARGET));
        }
        // The word needs an accepted hate entry: a warrior that only sees the enemy has none.
        let (out, _) = run(11, false);
        assert_eq!(out, BattleOutcome::StandDown, "no hate, no word");
    }

    /// simfix21 (owner 11-26, "pets/summons do not chase and attack enemies on their own"): a
    /// pet that has seen an enemy (AGGROED) takes its master's hate table (0x0075E982) and goes
    /// after what the master fights. It stays when the master fights nothing, when it has seen
    /// nothing itself, when it holds position, and an ordinary unit never reads a master's table
    /// (so it has no may-move word and stands down - COMBAT-01-40).
    #[test]
    fn a_pet_goes_after_what_its_master_fights() {
        let run = |kind: u8, hate: u16, seen: bool, hold: bool| {
            let mut w = world();
            let mut master = figure(1, PLAYER, 18, 20);
            if hate != 0 {
                master.hate[0] = HateEntry {
                    figure: 5,
                    aggro: 0,
                    hate,
                };
            }
            let mut pet = figure(1, PLAYER, 20, 20);
            pet.job.task = kind;
            pet.master = 3;
            pet.hold = hold;
            if seen {
                pet.flags |= figure_flags::AGGROED;
            }
            w.insert(3, master);
            w.insert(9, pet);
            w.insert(5, figure(0, BEAST, 28, 20));
            // A pet that saw the enemy had it stored by the last look (0x007635D3); one that
            // saw nothing has an empty list and stays calm, which leaves it alone.
            if seen {
                w.tick = 9;
                w.sight_pass();
            }
            w.battle_check(9)
        };
        let pet = crate::figure::KIND_PET;
        assert_eq!(run(pet, 1, true, false), BattleOutcome::Hunt(5));
        // No fight to join: no accepted entry sets the word, and the pet's own table is empty.
        assert_eq!(run(pet, 0, true, false), BattleOutcome::StandDown);
        assert_eq!(
            run(pet, 1, false, false),
            BattleOutcome::None,
            "not angry, and the last look saw nothing to list"
        );
        assert_eq!(run(pet, 1, true, true), BattleOutcome::None, "hold");
        // An ordinary unit reads no master's table: no `Hunt`, only the stand-down.
        assert_eq!(run(11, 1, true, false), BattleOutcome::StandDown, "a unit");
    }

    /// O5-27: a rune hero that its own check drew out of its post walks back there when the fight
    /// is over; not when the player ordered it meanwhile, and not a follower.
    #[test]
    fn a_rune_hero_that_chased_walks_back_to_its_post() {
        let drawn = |master: u16| {
            let mut w = world();
            let mut f = figure(1, PLAYER, 20, 20);
            f.job.task = crate::heroes::KIND_HERO;
            f.master = master;
            engage(&mut f, 9, 5);
            w.insert(9, f);
            w.insert(5, figure(0, BEAST, 28, 20));
            assert_eq!(w.battle_check(9), BattleOutcome::Hunt(5));
            w
        };
        let walk_of = |w: &World| {
            w.figure(9)
                .map(|f| {
                    if f.next_job.walk_to != (0, 0) {
                        f.next_job.walk_to
                    } else {
                        f.job.walk_to
                    }
                })
                .unwrap()
        };
        // The fight is over, the hero stands 8 cells from its post.
        let mut w = drawn(0);
        assert_eq!(w.hunt_origin.get(&9), Some(&Cell::new(20, 20)));
        w.figure_mut(5).unwrap().flags |= figure_flags::DEAD;
        {
            let f = w.figure_mut(9).unwrap();
            f.cell = Cell::new(28, 20);
            f.job.id = JobId::WARRIOR_NOTHING;
        }
        w.battle_check(9);
        assert!(w.hunt_origin.is_empty(), "once");
        let walk = walk_of(&w);
        assert!(
            (i32::from(walk.0) - 20).abs() <= 2 && (i32::from(walk.1) - 20).abs() <= 2,
            "back to the post: {walk:?}"
        );
        // A follower has no post of its own.
        let w = drawn(3);
        assert!(w.hunt_origin.is_empty());
    }

    /// The avatar's own setting (ours, F5-2 owner 2026-11-20): mode 0 stands as the engine's
    /// avatar does (COMBAT-01-33); modes 1 and 2 walk at an enemy out of reach inside the chase
    /// limit; a held position or a pending player order is left alone.
    #[test]
    fn the_avatars_auto_attack_setting_decides_the_chase() {
        let run = |mode: u8, hold: bool| {
            let mut w = world();
            w.set_auto_attack(mode, 2);
            w.set_avatar_chase(true);
            let mut f = figure(1, PLAYER, 20, 20);
            f.job.task = crate::figure::KIND_AVATAR;
            f.hold = hold;
            engage(&mut f, 9, 5);
            w.insert(9, f);
            w.insert(5, figure(0, BEAST, 28, 20));
            w.battle_check(9)
        };
        assert_eq!(run(0, false), BattleOutcome::None, "mode 0 stands");
        assert_eq!(run(1, false), BattleOutcome::Hunt(5), "mode 1 walks");
        assert_eq!(run(2, false), BattleOutcome::Hunt(5), "mode 2 walks");
        assert_eq!(run(1, true), BattleOutcome::None, "hold stands");
        // A fresh world is the engine's: with the avatar's mode at its default 1 and the chase
        // never switched on, the avatar stands (COMBAT-01-33; the trace tests rely on this).
        let mut w = world();
        let mut f = figure(1, PLAYER, 20, 20);
        f.job.task = crate::figure::KIND_AVATAR;
        engage(&mut f, 9, 5);
        w.insert(9, f);
        w.insert(5, figure(0, BEAST, 28, 20));
        assert_eq!(
            w.battle_check(9),
            BattleOutcome::None,
            "the engine's avatar stands"
        );
    }

    /// The avatar's chase is bounded by the cell it stood on when the first shooter drew it out
    /// (ours, `avatar_chase_base`): a second shooter that is within the chase limit of where the
    /// avatar has got to, but beyond it from that cell, is not followed - a chain of shooters
    /// cannot lead the avatar across the map - and the avatar walks back to the cell afterwards.
    #[test]
    fn the_avatars_chase_is_bounded_by_where_it_was_first_shot_and_it_walks_back() {
        let setup = |base: Option<Cell>| {
            let mut w = world();
            w.set_auto_attack(1, 2);
            w.set_avatar_chase(true);
            w.avatar_chase_base = base;
            let mut f = figure(1, PLAYER, 20, 20);
            f.job.task = crate::figure::KIND_AVATAR;
            engage(&mut f, 9, 5);
            w.insert(9, f);
            w.insert(5, figure(0, BEAST, 44, 20));
            w
        };
        // Fresh: the avatar is drawn out and remembers where it stood.
        let mut w = setup(None);
        assert_eq!(w.battle_check(9), BattleOutcome::Hunt(5));
        assert_eq!(w.avatar_chase_base, Some(Cell::new(20, 20)));
        // The same shooter, but the avatar was drawn out from far behind: beyond the limit. The
        // avatar is the engine's `bMainChar` and stands down (0x0075BB20 -> 0x007607A7) instead
        // of staying in its old job.
        let mut w = setup(Some(Cell::new(2, 20)));
        assert_eq!(
            w.battle_check(9),
            BattleOutcome::StandDown,
            "beyond the first cell's limit"
        );
        // The fight is over: the avatar walks back to the cell it was drawn from, once.
        let mut w = world();
        w.set_auto_attack(1, 2);
        w.set_avatar_chase(true);
        let mut f = figure(1, PLAYER, 28, 20);
        f.job.task = crate::figure::KIND_AVATAR;
        f.flags |= figure_flags::GOT_AGGRO;
        w.insert(9, f);
        w.avatar_chase_base = Some(Cell::new(20, 20));
        w.battle_check(9);
        assert_eq!(w.avatar_chase_base, None);
        let walk = w
            .figure(9)
            .map(|f| {
                if f.next_job.walk_to != (0, 0) {
                    f.next_job.walk_to
                } else {
                    f.job.walk_to
                }
            })
            .expect("the avatar");
        assert!(
            (i32::from(walk.0) - 20).abs() <= 2 && (i32::from(walk.1) - 20).abs() <= 2,
            "walks back to (20,20): {walk:?}"
        );
    }

    /// A shooter out of the avatar's blow's band draws the idle avatar after it when the setting's
    /// chase is on (PARITY "Auto-attack", owner 2026-11-20): the idle check's own arm, and the
    /// cycle end's re-pick must give the same answer - the fight begins with the chase, so from
    /// the second cycle on the only decision left is [`World::repick_at_cycle_end`]. Both read the
    /// engine's may-move word, which the avatar's kind (10, `bMainChar`) fails; ours grants the
    /// chase from the setting instead. Owner 2026-12-02's "autoattack seems to lack chasing
    /// again" is this pair drifting apart, so it is pinned here in one place.
    #[test]
    fn the_avatars_setting_drives_both_the_start_and_the_cycle_end_of_a_chase() {
        // Eight cells off: out of the blow's 1..1 band, inside the 40-cell chase limit.
        let build = |chase: bool, mode: u8, parked: bool| {
            let mut w = world();
            w.set_auto_attack(mode, 2);
            w.set_avatar_chase(chase);
            let mut me = figure(1, PLAYER, 20, 20);
            me.job.task = crate::figure::KIND_AVATAR;
            // The shooter hit the avatar: record_attack's provoked 12,000 and hate 100.
            engage(&mut me, 9, 5);
            if parked {
                // What a chase in progress looks like: job 40 on that shooter, out of the band.
                me.job.id = JobId::HIT_TARGET;
                me.job.flags = job_flags::CHECK_BATTLE | job_flags::RUN_MODE;
                me.job.target = crate::job::JobTarget {
                    kind: 1,
                    index: 5,
                    x: 28,
                    y: 20,
                };
            }
            w.insert(9, me);
            w.insert(5, figure(0, BEAST, 28, 20));
            w
        };
        // The idle check's start.
        assert_eq!(
            build(true, 1, false).battle_check(9),
            BattleOutcome::Hunt(5)
        );
        assert_eq!(build(false, 0, false).battle_check(9), BattleOutcome::None);
        // The cycle end of a chase in progress: the same answer.
        let mut w = build(true, 1, true);
        assert_eq!(
            w.repick_at_cycle_end(9),
            BattleOutcome::Hunt(5),
            "the cycle end keeps the chase the setting started"
        );
        assert_eq!(w.figure(9).map(|f| f.job.id), Some(JobId::HUNT_TARGET));
        // With the setting off the avatar stands as the engine's does, as in the idle check.
        assert_eq!(
            build(false, 0, true).repick_at_cycle_end(9),
            BattleOutcome::StandDown,
            "no setting, no chase - the engine's stand-ground"
        );
    }

    /// The target the avatar's **own** fight picked walks out of its blow (the regression sweep's
    /// case 8, "avatar does not chase an autoattacked target"): the fight is job 40 on an enemy the
    /// avatar walked at or blew at, and when that enemy leaves the one-cell blow the avatar's own
    /// row must send it after. The engine stands every avatar down at an out-of-reach target
    /// (`0x0075BB20`: `bMainChar` `+0x3F2C`, kind 10 -> `0x007607A7`); ours walks it while the
    /// setting says so (PARITY "Auto-attack", modes 1 and 2, and only out of reach - in reach the
    /// blow is the fight, COMBAT-01-33).
    ///
    /// **Measured against the released 0.2.2** (`36ed82bd5`, the owner's build) with this same
    /// fixture: 0.2.2 answers `Hunt` for the setting **off as well as on** - its cycle end never
    /// read the row (`World::may_move` had no `bMainChar` exclusion there, so the engine word
    /// walked the avatar whatever the player chose), which is the owner's report: with
    /// `Game.AvatarAutoAttack = 2` the avatar does what that word says, not what the row says.
    /// Round 29's fix makes the setting the only thing that walks it; this test fails on 0.2.2.
    #[test]
    fn the_avatars_setting_chases_the_target_its_own_fight_lost() {
        let build = |chase: bool, mode: u8, grew: bool| {
            let mut w = world();
            w.set_auto_attack(mode, 2);
            w.set_avatar_chase(chase);
            let mut me = figure(1, PLAYER, 20, 20);
            me.job.task = crate::figure::KIND_AVATAR;
            // The fight the avatar started: job 40 on the target, with the fight start's own point
            // of hate (0x0075A930's tail, written for a chase start and for the avatar's blow now).
            me.flags |= figure_flags::AGGROED;
            crate::combat::add_hate(&mut me, 5, 1);
            me.job.id = JobId::HIT_TARGET;
            me.job.flags = job_flags::CHECK_BATTLE | job_flags::RUN_MODE;
            me.job.target = crate::job::JobTarget {
                kind: 1,
                index: 5,
                x: 24,
                y: 20,
            };
            w.insert(9, me);
            // The target stood beside the avatar and stepped four cells out of the blow's 1..1
            // band; `grew` is the far case, past the 40-cell chase limit.
            let at = if grew { 20 + 45 } else { 24 };
            w.insert(5, figure(0, BEAST, at, 20));
            w
        };
        // The setting's chase on: the avatar follows its own target out of its blow.
        let mut w = build(true, 2, false);
        assert_eq!(
            w.repick_at_cycle_end(9),
            BattleOutcome::Hunt(5),
            "the avatar follows the target its own fight lost"
        );
        assert_eq!(w.figure(9).map(|f| f.job.id), Some(JobId::HUNT_TARGET));
        // The setting off: the engine's stand-ground, as for every out-of-reach avatar.
        assert_eq!(
            build(false, 0, false).repick_at_cycle_end(9),
            BattleOutcome::StandDown,
            "no setting, no chase"
        );
        // Past the chase limit the setting's arm ends too (the leash is the same 40 cells).
        assert_eq!(
            build(true, 2, true).repick_at_cycle_end(9),
            BattleOutcome::StandDown,
            "beyond the chase limit"
        );
    }

    #[test]
    fn a_formation_on_the_move_does_not_fight_and_an_arrived_one_does() {
        // (0x0075AECF), unless the figure's activity is 3 (the AI group "attack").
        let setup = |arrived: bool, activity: u8| {
            let mut w = world();
            let mut a = figure(1, PLAYER, 20, 20);
            engage(&mut a, 9, 5);
            a.activity = activity;
            w.insert(9, a);
            w.insert(10, figure(1, PLAYER, 22, 20));
            w.insert(5, figure(0, BEAST, 21, 21));
            assert!(w.toggle_formation(&[9, 10], crate::formation::kind::LOOSE));
            let id = w.figure(9).unwrap().formation;
            let f = w.formations.get_mut(id).unwrap();
            f.leader = (21, 20);
            f.target = if arrived { (21, 20) } else { (30, 30) };
            w
        };
        assert_eq!(setup(false, 0).battle_check(9), BattleOutcome::None);
        assert_eq!(setup(false, 3).battle_check(9), BattleOutcome::Attack(5));
        assert_eq!(setup(true, 0).battle_check(9), BattleOutcome::Attack(5));
    }

    /// RACE-01-12: a rune hero (kind 9) adopts the enemies its friends fight, weighted by its
    /// race's `AggressionAdaptation` (`0x0075B7CE` at `its entry write`: `entry.aggro +=
    /// AggressionAdaptation * (friend's hate + aggro / 10) / 100`). The elf (100) takes the
    /// friend's enemy over its own; the dark elf (30) keeps its own.
    #[test]
    fn a_hero_adopts_a_friends_enemy_by_its_races_aggression_adaptation() {
        let build = |adaptation: u8| {
            let row = |faction| RaceBattle {
                faction,
                vis_day: 20,
                vis_night: 8,
                hear_range: 3,
                aggro_range: 50,
                aggression_adaptation: adaptation,
                ..RaceBattle::default()
            };
            let mut w = World::new(
                MapGrid::flat(64),
                JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500), (JobId::HIT_TARGET, 1300)]),
            );
            w.set_battle_rules(BattleRules::from_rows(
                &[(PLAYER, row(1)), (BEAST, row(2))],
                &[((1, 2), -100), ((2, 1), -100), ((1, 1), 100), ((2, 2), 100)],
            ));
            let rules = crate::rules::Rules::default();
            // The hero (kind 9) at (20, 20), its friend beside it, two enemies out of its sight
            // (25 and 26 cells: the area scan culls them at 20, the own-hate scan keeps them).
            // The friend's enemy at 25 cells is inside the engine's 35-cell bound of the
            // friend-help pass (0x0075B500(+0x129D2/+0x129D4, enemy, 0, 0x23)); the pass has no
            // "in the friend's own reach" filter, so the friend's melee reach does not matter
            // here (COMBAT-01-32).
            let mut hero = figure(1, PLAYER, 20, 20);
            hero.job.task = crate::figure::KIND_HERO;
            crate::combat::set_aggro(&mut hero, 1, 40, 12000, &rules); // its own enemy: weight 1300
            w.insert(1, hero);
            let mut friend = figure(1, PLAYER, 21, 20);
            crate::combat::set_aggro(&mut friend, 2, 41, 12000, &rules);
            crate::combat::add_hate(&mut friend, 41, 2700); // weight 2800 + 1200 = 4000
            w.insert(2, friend);
            w.insert(40, figure(0, BEAST, 45, 20)); // only the hero holds this one
            w.insert(41, figure(0, BEAST, 46, 20)); // only the friend holds this one
                                                    // The sight pass fills the friend list the battle check walks (0x0075E6C3):
                                                    // figure 1's turn (1 % 16 == 1).
            w.tick = 1;
            w.sight_pass();
            w
        };
        // Adaptation 100: the adopted weight (4000) outweighs the hero's own (1300).
        assert_eq!(
            build(100).battle_pick_action(1),
            Some((41, AttackKind::Melee))
        );
        // Adaptation 30: the adopted weight (1200) no longer beats the hero's own.
        assert_eq!(
            build(30).battle_pick_action(1),
            Some((40, AttackKind::Melee))
        );
    }

    /// COMBAT-01-32: the friend-help pass adopts a friend's enemy only inside **35 cells of the
    /// checker's cell** (0x0075B7CE's `0x0075B500(+0x129D2/+0x129D4, enemy, 0, 0x23)`); 36 cells
    /// out, the friend's fight is not the checker's. This is the bound that keeps a companion
    /// from running sixty cells after a friend's enemy (B5; corrected to the cell by COMBAT-01-40).
    #[test]
    fn a_friends_enemy_beyond_the_checkers_35_cells_is_not_adopted() {
        let build = |enemy_x: u16| {
            let row = |faction| RaceBattle {
                faction,
                vis_day: 20,
                vis_night: 8,
                hear_range: 3,
                aggro_range: 50,
                aggression_adaptation: 100,
                ..RaceBattle::default()
            };
            let mut w = World::new(
                MapGrid::flat(80),
                JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500), (JobId::HIT_TARGET, 1300)]),
            );
            w.set_battle_rules(BattleRules::from_rows(
                &[(PLAYER, row(1)), (BEAST, row(2))],
                &[((1, 2), -100), ((2, 1), -100), ((1, 1), 100), ((2, 2), 100)],
            ));
            let mut hero = figure(1, PLAYER, 20, 20);
            hero.job.task = crate::figure::KIND_HERO;
            w.insert(1, hero);
            let mut friend = figure(1, PLAYER, 21, 20);
            crate::combat::set_aggro(&mut friend, 2, 41, 12000, &crate::rules::Rules::default());
            w.insert(2, friend);
            w.insert(41, figure(0, BEAST, enemy_x, 20));
            // The friend list the check walks comes from the sight pass (0x0075E6C3).
            w.tick = 1;
            w.sight_pass();
            w
        };
        // 35 cells from the hero's cell (it has no destination): adopted.
        assert_eq!(build(55).battle_pick(1), Some(41));
        // 36 cells: not adopted.
        assert_eq!(build(56).battle_pick(1), None);
    }

    /// COMBAT-01-32 round 4's test is **retired openly** (COMBAT-01-40 item 3): its second and
    /// third cases asserted that both hate arms count their 35 cells from the base point, which
    /// the engine does not do - 0x0075E982 and 0x0075B7CE pass `+0x129D2/+0x129D4`, the figure's
    /// **cell** (record +0/+2, filled by 0x00762EE8), to `0x0075B500(..., 0, 0x23)`. The base
    /// point is the 40-cell leash's alone. 35 is adopted, 36 is not, and a destination 40 cells
    /// east changes nothing.
    #[test]
    fn the_hate_tables_35_cells_are_measured_from_the_cell() {
        let build = |enemy_x: u16, base_x: u16| {
            let row = |faction| RaceBattle {
                faction,
                vis_day: 20,
                vis_night: 8,
                hear_range: 3,
                aggro_range: 50,
                ..RaceBattle::default()
            };
            let mut w = World::new(
                MapGrid::flat(128),
                JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500), (JobId::HIT_TARGET, 1300)]),
            );
            w.set_battle_rules(BattleRules::from_rows(
                &[(BEAST, row(2)), (PLAYER, row(1))],
                &[((1, 2), -100), ((2, 1), -100), ((1, 1), 100), ((2, 2), 100)],
            ));
            let rules = crate::rules::Rules::default();
            // A monster (owner 0: the area scan does not serve it, T-001) at (20,20) with one
            // enemy in its own hate table and a destination (the base point) at `base_x`.
            let mut me = figure(0, BEAST, 20, 20);
            if base_x != 20 {
                me.destination = Cell::new(base_x, 20);
            }
            crate::combat::set_aggro(&mut me, 1, 40, 12000, &rules);
            w.insert(1, me);
            w.insert(40, figure(1, PLAYER, enemy_x, 20));
            w
        };
        // The checker's cell is (20,20): 35 is adopted, 36 is not.
        assert_eq!(build(55, 20).battle_pick(1), Some(40));
        assert_eq!(build(56, 20).battle_pick(1), None);
        // A destination 40 cells east changes nothing: the enemy 4 from the cell is adopted
        // although it is 36 from the destination, and one 4 from the destination is not although
        // it is only 36 from the cell.
        assert_eq!(build(24, 60).battle_pick(1), Some(40));
        assert_eq!(build(56, 60).battle_pick(1), None);
    }

    #[test]
    fn friends_and_the_dead_are_no_targets() {
        // The sight scan keeps its hostility test (COMBAT-01-40 row 22); the own-table arm does
        // not, and `a_hate_entry_naming_a_friend_is_a_candidate` pins that (SCRIPT-02-37).
        let mut w = world();
        let mut hero = figure(1, PLAYER, 20, 20);
        hero.flags |= figure_flags::AGGROED;
        w.insert(9, hero);
        // Same faction, in sight and in reach, with no entry naming it: no enemy, no target.
        w.insert(5, figure(1, PLAYER, 21, 20));
        assert_eq!(w.battle_pick(9), None);
        // A dead enemy is no target, even named by an entry of the own table.
        let mut me = figure(1, PLAYER, 20, 20);
        me.flags |= figure_flags::AGGROED;
        engage(&mut me, 9, 5);
        w.insert(9, me);
        let mut corpse = figure(0, BEAST, 21, 20);
        corpse.flags |= figure_flags::DEAD;
        w.insert(5, corpse);
        assert_eq!(w.battle_pick(9), None);
    }

    /// The decision's candidate gate (0x0075C5C1 -> 0x006FED30, RTS-01-13): a figure with the
    /// untargetable bit 0x20000 - a tower's shooter - is no candidate even when an own-table
    /// entry names it. Without the flag the same entry is taken (the fixture proves the flag is
    /// the gate); the target stands 25 cells off, beyond the checker's 20-cell vision, so only
    /// the own-table arm can reach it.
    #[test]
    fn a_tower_shooter_is_no_candidate() {
        let build = |tower: bool| {
            let mut w = world();
            let mut me = figure(1, PLAYER, 20, 20);
            me.job.task = 11;
            me.flags |= figure_flags::AGGROED;
            me.hate[0] = HateEntry {
                figure: 5,
                aggro: 0,
                hate: 5000,
            };
            w.insert(9, me);
            let mut crew = figure(0, BEAST, 45, 20);
            if tower {
                crew.flags |= figure_flags::TOWER;
            }
            w.insert(5, crew);
            w
        };
        assert_eq!(build(false).battle_pick(9), Some(5));
        assert_eq!(build(true).battle_pick(9), None);
    }

    /// SCRIPT-02-37 (0x0075E982, COMBAT-01-40 row 22): the pick's own-table arm has **no**
    /// hostility test. A `hate` entry naming a friend is a candidate, so a scripted
    /// `AttackTarget` on a friend keeps the figure at it after its order is spent; a kind-11
    /// warrior chases it out of reach, a kind-0 figure stands down there and blows it in reach,
    /// and the entry keeps it after the figure changed side.
    #[test]
    fn a_hate_entry_naming_a_friend_is_a_candidate() {
        let build = |task: u8, friend_x: u16| {
            let mut w = world();
            let mut me = figure(1, PLAYER, 20, 20);
            me.job.task = task;
            me.flags |= figure_flags::AGGROED;
            me.hate[0] = HateEntry {
                figure: 5,
                aggro: 0,
                hate: 5000,
            };
            w.insert(9, me);
            w.insert(5, figure(1, PLAYER, friend_x, 20));
            w
        };
        // The fixture proves the pair is not hostile, it does not take it on faith.
        let friend = build(11, 40);
        assert!(
            !friend.enemies(friend.figure(9).unwrap(), friend.figure(5).unwrap()),
            "one owner and one faction: no enemy"
        );
        assert_eq!(build(11, 40).battle_check(9), BattleOutcome::Hunt(5));
        // A figure of no warrior kind stands down out of reach and blows the friend in reach.
        assert_eq!(build(0, 40).battle_check(9), BattleOutcome::StandDown);
        assert_eq!(build(0, 21).battle_check(9), BattleOutcome::Attack(5));
        // The entry was written against an enemy and the figure changed side: still taken.
        let changed = |enemy: bool| {
            let mut w = build(11, 40);
            let t = w.figure_mut(5).unwrap();
            t.owner = if enemy { 2 } else { 1 };
            t.race = if enemy { BEAST } else { PLAYER };
            w
        };
        let mut enemy = changed(true);
        let mut friend = changed(false);
        assert!(enemy.enemies(enemy.figure(9).unwrap(), enemy.figure(5).unwrap()));
        assert!(!friend.enemies(friend.figure(9).unwrap(), friend.figure(5).unwrap()));
        assert_eq!(enemy.battle_check(9), BattleOutcome::Hunt(5));
        assert_eq!(friend.battle_check(9), BattleOutcome::Hunt(5));
    }

    #[test]
    fn an_order_in_force_is_resumed_not_overridden() {
        // The manual hit target mode (0x0075AECF): while the figure is in the ordered chain
        // (job 40 for a blow, 39 while chasing), the check goes on with the ordered target and
        // picks no other. The idle that ends the chain drops the order (COMBAT-01-14).
        let mut w = world();
        let mut hero = figure(1, PLAYER, 20, 20);
        hero.manual = Some(crate::figure::ManualOrder {
            target: 5,
            action: MELEE_ACTION,
            sub: 1,
        });
        hero.job.id = JobId::HIT_TARGET;
        hero.job.flags |= job_flags::MANUAL_HIT_TARGET;
        w.insert(9, hero);
        w.insert(5, figure(0, BEAST, 21, 20));
        // The order is resumed — a continuation, not the AI starting a fight (COMBAT-01-14).
        assert_eq!(w.battle_check(9), BattleOutcome::Continue(5));
        assert_eq!(w.figure(9).unwrap().job.id, JobId::HIT_TARGET);
        assert_eq!(w.figure(9).unwrap().job.target.index, 5);
        assert!(
            w.figure(9).unwrap().job.flags & job_flags::MANUAL_HIT_TARGET != 0,
            "the order stays in force while the chain runs"
        );
    }

    #[test]
    fn an_order_in_force_does_not_restart_the_swing_it_is_fighting() {
        // The manual hit target mode continues the ordered blow (COMBAT-01-14): while job 40 is
        // already running at the ordered target the check must not call `engage_manual` again.
        // Re-entering job 40 sets REDO and the handler runs twice in the turn, which clears a dual
        // wielder's left-next flag and locks every blow to the left hand (FIG-JOB-T4 rule 2).
        let mut w = world();
        let mut hero = figure(1, PLAYER, 20, 20);
        hero.manual = Some(crate::figure::ManualOrder {
            target: 5,
            action: MELEE_ACTION,
            sub: 1,
        });
        hero.job.id = JobId::HIT_TARGET;
        hero.job.flags |= job_flags::MANUAL_HIT_TARGET;
        hero.job.target = crate::job::JobTarget {
            kind: 1,
            index: 5,
            x: 21,
            y: 20,
        };
        hero.job.action_type = crate::figure::DUAL_WIELD_ACTION;
        hero.flags &= !figure_flags::HIT_LEFT_HAND_NEXT;
        hero.countdown = 7;
        hero.anim_length = 13;
        w.insert(9, hero);
        w.insert(5, figure(0, BEAST, 21, 20));

        assert_eq!(w.battle_check(9), BattleOutcome::Continue(5));
        let f = w.figure(9).unwrap();
        assert_eq!(f.job.id, JobId::HIT_TARGET);
        assert_eq!(f.job.target.index, 5);
        assert_eq!(
            f.job.action_type,
            crate::figure::DUAL_WIELD_ACTION,
            "the left-hand action of the running blow is kept"
        );
        assert_eq!(
            f.flags & figure_flags::HIT_LEFT_HAND_NEXT,
            0,
            "the hand flag of the running blow is kept"
        );
        assert_eq!(f.countdown, 7, "the cycle countdown is not reloaded");
        assert_eq!(f.anim_length, 13, "the cycle length is not reloaded");
        assert!(!f.has_flag(figure_flags::REDO), "the handler runs once");
    }

    /// Every blow and shot hits for top damage and the resistance test fails.
    struct HardHit;
    impl RollSource for HardHit {
        fn swing(&mut self, _: &mut GameRng, ctx: &SwingContext) -> SwingRoll {
            SwingRoll {
                raw: ctx.max_damage,
                hit: true,
            }
        }
        fn resisted(&mut self, _: &mut GameRng, _: &ResistContext) -> bool {
            false
        }
    }

    /// A stepped battle world with the combat job dwells and a deterministic blow.
    fn battle_world() -> World {
        let jobs = JobTable::from_millis(&[
            (JobId::WARRIOR_NOTHING, 500),
            (JobId::HIT_TARGET, 1300),
            (AIM, 700),
            (crate::ranged::RECOVER, 700),
            (JobId::MANUAL_WALK_TO_TARGET, 790),
            (JobId::HUNT_TARGET, 790),
        ]);
        let mut w = World::new(MapGrid::flat(64), jobs);
        w.set_battle_rules(rules());
        w.handlers.rolls = Box::new(HardHit);
        w
    }

    fn melee_fighter(owner: u16, race: u8, x: u16, y: u16) -> Figure {
        let mut f = figure(owner, race, x, y);
        f.melee = crate::figure::Weapon {
            min_damage: 10,
            max_damage: 10,
            min_range: 1,
            max_range: 1,
            speed: 100,
            kind: 4,
            material: 1,
        };
        f.stats.strength.base = 50;
        f.stats.life.base = 2_000;
        f.stats.life.used = 0;
        f
    }

    fn passive_target(x: u16, y: u16) -> Figure {
        let mut f = melee_fighter(0, BEAST, x, y);
        f.job.flags = 0;
        f
    }

    fn step_swings(w: &mut World, planner: &mut GridPlanner) -> Vec<u64> {
        w.step(planner);
        w.take_events()
            .into_iter()
            .filter_map(|e| match e {
                GameEvent::Swing {
                    attacker: 9,
                    target: 5,
                    ..
                } => Some(w.tick),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_manual_blow_follows_a_target_that_walks_away() {
        // Before 5527d994e the first blow was at tick 8 and the follow-up strike at tick 75.
        let mut w = battle_world();
        w.insert(9, melee_fighter(1, PLAYER, 20, 20));
        w.insert(5, passive_target(21, 20));
        w.order_attack(9, 5);
        let mut planner = GridPlanner;
        let mut first = None;
        for _ in 0..80 {
            let ticks = step_swings(&mut w, &mut planner);
            if let Some(&tick) = ticks.first() {
                first = Some((tick, w.figure(9).unwrap().cell));
                break;
            }
        }
        let (first_tick, first_cell) = first.expect("the first blow lands");
        assert!(first_tick <= 8, "no later first blow: {first_tick}");
        assert_eq!(first_cell, Cell::new(20, 20));
        // The target walks three cells away during the next cycle.
        w.figure_mut(5).unwrap().cell = Cell::new(24, 20);
        let mut followed = false;
        let mut second = None;
        let mut idle_while_alive = false;
        for _ in 0..400 {
            let ticks = step_swings(&mut w, &mut planner);
            let f = w.figure(9).unwrap().clone();
            if f.job.id == JobId::HUNT_TARGET {
                followed = true;
            }
            if f.job.id == JobId::WARRIOR_NOTHING
                && !w.figure(5).unwrap().has_flag(figure_flags::DEAD)
            {
                idle_while_alive = true;
            }
            if let Some(&tick) = ticks.first() {
                second = Some((tick, f.job.id, f.cell));
                break;
            }
        }
        assert!(followed, "the blow turns into a chase");
        let (second_tick, _, at) = second.expect("a second blow lands");
        assert!(
            second_tick <= 75,
            "no later follow-up strike than the tick 75 before the fix: {second_tick}"
        );
        assert!(second_tick > first_tick);
        assert!(
            distance_squared(at, Cell::new(24, 20)) <= 2,
            "it followed the target and struck from beside it; at {at:?}"
        );
        assert!(
            !idle_while_alive,
            "it never stands idle while the target lives"
        );
    }

    #[test]
    fn a_manual_chase_strikes_when_the_target_comes_into_reach() {
        // Before 5527d994e the first blow was at tick 8 and the strike at the new adjacent cell
        // came at tick 75.
        let mut w = battle_world();
        w.insert(9, melee_fighter(1, PLAYER, 20, 20));
        w.insert(5, passive_target(21, 20));
        w.order_attack(9, 5);
        let mut planner = GridPlanner;
        let mut first = None;
        for _ in 0..80 {
            let ticks = step_swings(&mut w, &mut planner);
            if let Some(&tick) = ticks.first() {
                first = Some(tick);
                break;
            }
        }
        let first_tick = first.expect("the first blow lands");
        assert!(first_tick <= 8, "no later first blow: {first_tick}");
        // The target leaves the blow's reach; the blow becomes a chase.
        w.figure_mut(5).unwrap().cell = Cell::new(27, 20);
        let mut chasing_cell = None;
        for _ in 0..80 {
            step_swings(&mut w, &mut planner);
            let f = w.figure(9).unwrap().clone();
            if f.job.id == JobId::HUNT_TARGET {
                chasing_cell = Some(f.cell);
                break;
            }
        }
        let at = chasing_cell.expect("the figure chases after its target");
        // The target steps beside the chaser, not back to the cell the chase was walking to.
        let beside = if at.y > 0 {
            Cell::new(at.x, at.y - 1)
        } else {
            Cell::new(at.x, at.y + 1)
        };
        w.figure_mut(5).unwrap().cell = beside;
        let mut struck = None;
        let mut idle_while_alive = false;
        for _ in 0..80 {
            let ticks = step_swings(&mut w, &mut planner);
            let f = w.figure(9).unwrap().clone();
            if f.job.id == JobId::WARRIOR_NOTHING {
                idle_while_alive = true;
            }
            if let Some(&tick) = ticks.first() {
                struck = Some((tick, f.job.id, f.cell));
                break;
            }
        }
        let (struck_tick, job, cell) = struck.expect("the chaser strikes the target in reach");
        assert!(
            struck_tick <= 75,
            "no later strike than the tick 75 before the fix: {struck_tick}"
        );
        assert!(struck_tick > first_tick);
        assert_eq!(job, JobId::HIT_TARGET);
        assert!(
            distance_squared(cell, beside) <= 2,
            "it struck from beside the target's new cell, not after walking to the old one: {cell:?}"
        );
        assert_ne!(cell, Cell::new(27, 20), "it did not walk to the old cell");
        assert!(!idle_while_alive);
    }

    #[test]
    fn a_manual_chase_drops_a_target_that_dies() {
        // Before 5527d994e the first blow was at tick 8; the chase then ended in job 42 with the
        // manual order cleared.
        let mut w = battle_world();
        w.insert(9, melee_fighter(1, PLAYER, 20, 20));
        w.insert(5, passive_target(21, 20));
        w.order_attack(9, 5);
        let mut planner = GridPlanner;
        let mut first = None;
        for _ in 0..80 {
            if let Some(&tick) = step_swings(&mut w, &mut planner).first() {
                first = Some(tick);
                break;
            }
        }
        assert!(
            first.is_some_and(|tick| tick <= 8),
            "no later first blow: {first:?}"
        );
        w.figure_mut(5).unwrap().cell = Cell::new(27, 20);
        let mut chasing = false;
        for _ in 0..80 {
            step_swings(&mut w, &mut planner);
            if w.figure(9).unwrap().job.id == JobId::HUNT_TARGET {
                chasing = true;
                break;
            }
            assert_ne!(
                w.figure(9).unwrap().job.id,
                JobId::WARRIOR_NOTHING,
                "no standing idle during the chase"
            );
        }
        assert!(chasing, "it is chasing before the target dies");
        w.deal_damage(0, 5, 20_000);
        assert!(w.figure(5).unwrap().has_flag(figure_flags::DEAD));
        let mut released = false;
        for _ in 0..40 {
            step_swings(&mut w, &mut planner);
            let f = w.figure(9).unwrap();
            if f.job.id != JobId::HUNT_TARGET && f.job.id != JobId::HIT_TARGET {
                released = true;
                break;
            }
        }
        let f = w.figure(9).unwrap();
        assert!(released, "the chase ends when its target dies");
        assert!(f.manual.is_none(), "the order is dropped with the target");
        assert_eq!(f.job.id, JobId::WARRIOR_NOTHING, "the chaser stands down");
    }

    #[test]
    fn the_idle_that_ends_the_chain_drops_the_manual_order() {
        // [trace T-001] the idle after 138 is 0xA0: the manual bit is gone, so the next check is
        // automatic and the figure does not repeat its ordered action (the round-35 finding).
        let mut w = world();
        let mut hero = figure(1, PLAYER, 20, 20);
        hero.manual = Some(crate::figure::ManualOrder {
            target: 5,
            action: MELEE_ACTION,
            sub: 1,
        });
        hero.job.id = JobId::HIT_TARGET;
        hero.job.flags |= job_flags::MANUAL_HIT_TARGET;
        engage(&mut hero, 9, 5);
        w.insert(9, hero);
        w.insert(5, figure(0, BEAST, 21, 20));
        w.set_idle(9, crate::handlers::IdleExit::Finished);
        let f = w.figure(9).unwrap();
        assert!(f.manual.is_none(), "the remembered order is over");
        assert_eq!(
            f.job.flags & job_flags::MANUAL_HIT_TARGET,
            0,
            "the idle carries no manual bit"
        );
        // The next check is automatic: the beast in reach is fought (the auto path), not resumed.
        assert_eq!(w.battle_check(9), BattleOutcome::Attack(5));
    }

    #[test]
    fn the_order_dies_with_its_target_and_the_next_enemy_is_fought() {
        let mut w = world();
        let mut hero = figure(1, PLAYER, 20, 20);
        hero.manual = Some(crate::figure::ManualOrder {
            target: 4,
            action: MELEE_ACTION,
            sub: 1,
        });
        hero.job.flags |= job_flags::MANUAL_HIT_TARGET;
        w.insert(9, hero);
        let mut corpse = figure(0, BEAST, 25, 25);
        corpse.flags |= figure_flags::DEAD;
        w.insert(4, corpse);
        // The next enemy is known from the hate table (the auto pick's candidates) and stands
        // adjacent: a player's figure never chases, it fights what is in reach.
        let mut enemy = figure(0, BEAST, 21, 20);
        engage(&mut enemy, 5, 9);
        w.insert(5, enemy);
        let mut hero = w.figure(9).cloned().unwrap();
        engage(&mut hero, 9, 5);
        w.insert(9, hero);
        // The stale order's tick picks nothing (the engine's manual arm does not pick); the
        // flag goes, and the next tick's check fights what is in reach (the test's own name).
        assert_eq!(w.battle_check(9), BattleOutcome::None);
        assert!(w.figure(9).unwrap().manual.is_none(), "the order is over");
        assert_eq!(w.battle_check(9), BattleOutcome::Attack(5));
    }

    #[test]
    fn a_manual_flag_without_an_order_does_not_pin_the_figure() {
        // A cast the battle AI started can leave MANUAL_HIT_TARGET on the idle job with no
        // order behind it: the stale flag goes and the automatic check runs.
        let mut w = world();
        let mut hero = figure(1, PLAYER, 20, 20);
        hero.job.flags |= job_flags::MANUAL_HIT_TARGET;
        w.insert(9, hero);
        let mut enemy = figure(0, BEAST, 21, 20);
        engage(&mut enemy, 5, 9);
        w.insert(5, enemy);
        let mut hero = w.figure(9).cloned().unwrap();
        engage(&mut hero, 9, 5);
        w.insert(9, hero);
        // The stale flag is dropped without a pick; the next tick's check runs automatically.
        assert_eq!(w.battle_check(9), BattleOutcome::None);
        assert_eq!(
            w.figure(9).unwrap().job.flags & job_flags::MANUAL_HIT_TARGET,
            0
        );
        assert_eq!(w.battle_check(9), BattleOutcome::Attack(5));
    }

    #[test]
    fn the_cheapest_enemy_per_point_of_hate_is_picked() {
        let mut w = world();
        let mut hero = figure(1, PLAYER, 20, 20);
        // Written by hand, so flagged by hand: the table counts only while AGGROED.
        hero.flags |= figure_flags::AGGROED;
        hero.hate[0] = HateEntry {
            figure: 5,
            aggro: crate::rules::Rules::default().provoked_aggro,
            hate: 100,
        };
        hero.hate[1] = HateEntry {
            figure: 6,
            aggro: crate::rules::Rules::default().provoked_aggro,
            hate: 100,
        };
        w.insert(9, hero);
        w.insert(5, figure(0, BEAST, 28, 20));
        w.insert(6, figure(0, BEAST, 23, 20));
        assert_eq!(w.battle_pick(9), Some(6), "the nearer one");
        // Much more hate on the far one tips it.
        let mut hero = w.figure(9).unwrap().clone();
        hero.hate[0].hate = 20_000;
        w.insert(9, hero);
        assert_eq!(w.battle_pick(9), Some(5));
    }

    /// The engine's stickiness (0x0075E982): a fighting figure's current job target has its rank
    /// word doubled, so an equally cheap enemy does not take the fight over. Without it a camp of
    /// guards is hit once each and none falls (WALK-GREYFELL: eleven goblins, one blow each,
    /// every one regenerated back).
    #[test]
    fn a_fighting_figure_keeps_its_target_by_the_doubled_rank() {
        let mut w = world();
        let mut hero = figure(1, PLAYER, 20, 20);
        hero.flags |= figure_flags::AGGROED;
        hero.job.id = JobId::HIT_TARGET;
        // The same hate for both (a first blow records {12000, 100}); both stand in blow reach,
        // so their costs are equal and only the rank decides.
        hero.hate[0] = HateEntry {
            figure: 5,
            aggro: 12_000,
            hate: 100,
        };
        hero.hate[1] = HateEntry {
            figure: 6,
            aggro: 12_000,
            hate: 100,
        };
        hero.job.target = crate::job::JobTarget {
            kind: 1,
            index: 6,
            x: 21,
            y: 21,
        };
        w.insert(9, hero);
        w.insert(5, figure(0, BEAST, 21, 20));
        w.insert(6, figure(0, BEAST, 21, 21));
        assert_eq!(
            w.battle_pick(9),
            Some(6),
            "the target in force keeps the fight (its rank is doubled)"
        );
        // With no fight in force the nearer one is picked.
        let mut hero = w.figure(9).unwrap().clone();
        hero.job.id = JobId::WARRIOR_NOTHING;
        hero.job.target = crate::job::JobTarget::default();
        w.insert(9, hero);
        assert_eq!(w.battle_pick(9), Some(5));
    }

    #[test]
    fn without_rules_the_hook_is_off() {
        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        let mut wolf = figure(0, BEAST, 20, 20);
        engage(&mut wolf, 5, 9);
        w.insert(5, wolf);
        w.insert(9, figure(1, PLAYER, 21, 21));
        assert_eq!(w.battle_check(5), BattleOutcome::None);
    }

    #[test]
    fn vision_blends_the_day_and_night_rows() {
        let r = rules();
        assert_eq!(r.vis_range(PLAYER, 256), 20);
        assert_eq!(r.vis_range(PLAYER, 0), 8);
        assert_eq!(r.vis_range(PLAYER, 128), 14);
        assert_eq!(r.vis_range(99, 256), 0);
    }

    #[test]
    fn out_of_reach_measures_the_excess_squared_distance() {
        assert_eq!(out_of_reach(2, 0, 1), 0, "a diagonal neighbour is in reach");
        assert_eq!(out_of_reach(4, 0, 1), 3);
        assert_eq!(out_of_reach(0, 2, 5), 4);
    }

    #[test]
    fn hold_position_fights_in_reach_and_never_moves() {
        // H10 (ours): a monster that would hunt stays put with Hold; in reach it still strikes.
        let mut w = world();
        let mut wolf = figure(0, BEAST, 20, 20);
        engage(&mut wolf, 5, 9);
        wolf.hold = true;
        w.insert(5, wolf);
        w.insert(9, figure(1, PLAYER, 24, 20));
        assert_eq!(w.battle_check(5), BattleOutcome::None);
        w.insert(9, figure(1, PLAYER, 21, 21));
        assert_eq!(w.battle_check(5), BattleOutcome::Attack(9));
    }

    /// The follower roles are **ours** (H11, `stance.rs`; PARITY): `Auto` is the engine's path
    /// untouched, `Aggressive` adds a chase beyond the engine's may-move word, and `Defensive`
    /// narrows the candidates to enemies engaged with the figure. Neither explicit role may
    /// suppress the engine's own chase: a kind-11 warrior with a hate entry moves whatever its
    /// role (0x0075BB20, COMBAT-01-40), while a kind-0 figure is no `bWarrior` and stands down
    /// unless the Aggressive role (ours) sends it.
    #[test]
    fn follower_roles_change_who_a_follower_fights() {
        use crate::stance::FollowerRole;
        let build = |kind: u8, role: FollowerRole, provoked: bool| {
            let mut w = world();
            let mut me = figure(1, PLAYER, 20, 20);
            me.job.task = kind;
            me.master = 7;
            me.role = role;
            if provoked {
                engage(&mut me, 9, 5);
            } else {
                me.flags |= figure_flags::AGGROED;
                me.hate[0] = HateEntry {
                    figure: 5,
                    aggro: 100,
                    hate: 50,
                };
            }
            w.insert(9, me);
            w.insert(5, figure(0, BEAST, 25, 20));
            w
        };
        // Kind 0: the engine's gate refuses a non-warrior, the Aggressive role (ours) does not.
        assert_eq!(
            build(0, FollowerRole::Auto, true).battle_check(9),
            BattleOutcome::StandDown
        );
        assert_eq!(
            build(0, FollowerRole::Aggressive, true).battle_check(9),
            BattleOutcome::Hunt(5)
        );
        // Kind 11: the engine's chase runs whatever the role; the roles only add or narrow the
        // candidates.
        for role in [
            FollowerRole::Auto,
            FollowerRole::Aggressive,
            FollowerRole::Defensive,
        ] {
            assert_eq!(
                build(crate::figure::KIND_UNIT, role, true).battle_check(9),
                BattleOutcome::Hunt(5),
                "{role:?}: the engine's chase"
            );
        }
        // Defensive ignores an enemy that is only known, and fights one engaged with it.
        let near = |role, provoked| {
            let mut w = build(crate::figure::KIND_UNIT, role, provoked);
            w.insert(5, figure(0, BEAST, 21, 20));
            w.battle_check(9)
        };
        assert_eq!(near(FollowerRole::Auto, false), BattleOutcome::Attack(5));
        assert_eq!(near(FollowerRole::Defensive, false), BattleOutcome::None);
        assert_eq!(
            near(FollowerRole::Defensive, true),
            BattleOutcome::Attack(5)
        );
    }

    #[test]
    fn an_npc_building_takes_the_relation_of_its_race() {
        // Race 0 is the viewer's own row (faction 1); the beasts (race 2) hate it (0x00968741).
        let row = |faction| RaceBattle {
            faction,
            ..RaceBattle::default()
        };
        let mut w = world();
        w.set_battle_rules(BattleRules::from_rows(
            &[(0, row(1)), (BEAST, row(2))],
            &[((1, 2), -100), ((2, 1), -100), ((1, 1), 100)],
        ));
        // An NPC building (owner 0) of the hostile race is hostile, not neutral (J14).
        assert_eq!(w.standing_of_building(1, 0, BEAST), Standing::Hostile);
        // One of the viewer's own race is friendly.
        assert_eq!(w.standing_of_building(1, 0, 0), Standing::Friendly);
        // Another player's building is hostile whatever its race.
        assert_eq!(w.standing_of_building(1, 2, 0), Standing::Hostile);
        // Without battle rules only the owner decides.
        let plain = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        assert_eq!(plain.standing_of_building(1, 0, BEAST), Standing::Neutral);
        assert_eq!(plain.standing_of_building(1, 2, 0), Standing::Hostile);
    }

    /// AI-02-14: the neutral-hostile-building half of the free game's win test (0x0096797A scans
    /// the 0x34-stride table). A neutral building of a hostile race counts, a friendly-race or a
    /// destroyed one does not, and a player-owned one is no *neutral* object.
    #[test]
    fn a_neutral_hostile_building_counts_in_the_free_games_win_test() {
        use crate::rts::construction::BuildingRecord;
        let row = |faction| RaceBattle {
            faction,
            ..RaceBattle::default()
        };
        let mut w = world();
        w.set_battle_rules(BattleRules::from_rows(
            &[(0, row(1)), (BEAST, row(2))],
            &[
                ((1, 2), -100),
                ((2, 1), -100),
                ((1, 1), 100),
                ((0, 2), -100),
                ((2, 0), -100),
            ],
        ));
        let building = |owner, race, health| BuildingRecord {
            cell: Cell::new(5, 5),
            owner,
            race,
            kind: 1,
            health,
            ..BuildingRecord::default()
        };
        w.rts.records.insert(1, building(0, BEAST, 5));
        assert!(w.hostile_neutral_building(1), "a hostile neutral building");
        w.rts.records.insert(1, building(0, 0, 5));
        assert!(!w.hostile_neutral_building(1), "the viewer's own race");
        w.rts.records.insert(1, building(0, BEAST, 0));
        assert!(!w.hostile_neutral_building(1), "a destroyed building");
        w.rts.records.insert(1, building(2, BEAST, 5));
        assert!(!w.hostile_neutral_building(1), "no neutral object");
    }

    /// RACE-01-10 bit 5 (r48): an ordinary melee figure whose race's `Flags` carries the bit
    /// attacks a perceived enemy building when no enemy figure is picked (the battle check's
    /// second scan, the `EnemyBuilding` pass). Without the bit the pass does not run.
    #[test]
    fn a_race_with_the_flag_attacks_a_perceived_enemy_building() {
        use crate::rts::construction::BuildingRecord;
        let mut w = world();
        w.handlers
            .spells
            .set_race_flags(PLAYER, crate::race::flags::ATTACKS_BUILDINGS);
        w.insert(9, figure(1, PLAYER, 20, 20));
        // An enemy building six cells away, inside the 20-cell day vision.
        w.rts.records.insert(
            7,
            BuildingRecord {
                cell: Cell::new(26, 20),
                owner: 2,
                kind: 1,
                health: 5,
                ..BuildingRecord::default()
            },
        );
        assert_eq!(w.battle_pick_building(9), Some(7));
        assert_eq!(w.battle_check(9), BattleOutcome::AttackBuilding(7));
        assert_eq!(
            w.figure(9).map(|f| f.next_job.id),
            Some(JobId::WALK_TO_ATTACK_BUILDING),
            "the building order starts job 141"
        );
        // Without the bit the pass is off: the figure stands down instead.
        w.handlers.spells.set_race_flags(PLAYER, 0);
        if let Some(f) = w.figure_mut(9) {
            f.job.id = JobId::WARRIOR_NOTHING;
            f.job.flags = job_flags::CHECK_BATTLE;
            f.next_job = crate::job::JobRecord::default();
            f.manual = None;
        }
        assert_eq!(w.battle_pick_building(9), None);
        assert_eq!(
            w.battle_check(9),
            BattleOutcome::StandDown,
            "no target left: the engine's stand-down clears the fight flags"
        );
        // A friendly building (the figure's own owner) is no target.
        w.handlers
            .spells
            .set_race_flags(PLAYER, crate::race::flags::ATTACKS_BUILDINGS);
        if let Some(r) = w.rts.records.get_mut(&7) {
            r.owner = 1;
        }
        assert_eq!(w.battle_pick_building(9), None);
    }

    /// COMBAT-01-14: an ordered building attack keeps its target whoever hits the figure - the check
    /// in its manual mode takes no candidate and draws nothing (0x0075AECF) - while one the figure
    /// started itself turns to the enemy beside it.
    #[test]
    fn an_ordered_building_attack_outlasts_an_attacker_and_an_own_one_does_not() {
        use crate::rts::construction::BuildingRecord;
        let build = |ordered: bool| {
            let mut w = world();
            w.insert(9, figure(1, PLAYER, 20, 20));
            w.insert(5, figure(2, PLAYER, 21, 20));
            w.rts.records.insert(
                7,
                BuildingRecord {
                    cell: Cell::new(26, 20),
                    owner: 2,
                    kind: 1,
                    health: 500,
                    ..BuildingRecord::default()
                },
            );
            if let Some(f) = w.figure_mut(9) {
                crate::combat::add_hate(f, 5, 5_000);
                f.flags |= figure_flags::AGGROED;
            }
            assert!(if ordered {
                w.order_attack_building(9, 7)
            } else {
                w.order_attack_building_auto(9, 7)
            });
            let _ = w.switch_pending(9);
            assert_eq!(
                w.figure(9).unwrap().job.id,
                JobId::WALK_TO_ATTACK_BUILDING,
                "the walk began"
            );
            w
        };
        let mut w = build(true);
        let rng = w.rng;
        for job in [JobId::WALK_TO_ATTACK_BUILDING, JobId::HIT_TARGET] {
            w.figure_mut(9).unwrap().job.id = job;
            for _ in 0..3 {
                assert_eq!(w.battle_check(9), BattleOutcome::None);
            }
            let f = w.figure(9).unwrap();
            assert_eq!(
                (f.job.id, f.job.target.kind, f.job.target.index),
                (job, 2, 7)
            );
            assert_ne!(f.job.flags & job_flags::MANUAL_HIT_TARGET, 0);
        }
        assert_eq!(w.rng, rng, "the manual mode draws nothing");

        let mut own = build(false);
        assert_eq!(
            own.figure(9).unwrap().job.flags & job_flags::MANUAL_HIT_TARGET,
            0
        );
        assert_eq!(own.battle_check(9), BattleOutcome::Attack(5));
    }

    /// A figure on its way to the building it picked itself is checked at every step and keeps
    /// walking: the same pick is no new start.
    #[test]
    fn a_picked_building_is_not_started_again_at_every_step() {
        use crate::rts::construction::BuildingRecord;
        let mut w = world();
        w.handlers
            .spells
            .set_race_flags(PLAYER, crate::race::flags::ATTACKS_BUILDINGS);
        w.insert(9, figure(1, PLAYER, 20, 20));
        w.rts.records.insert(
            7,
            BuildingRecord {
                cell: Cell::new(26, 20),
                owner: 2,
                kind: 1,
                health: 5,
                ..BuildingRecord::default()
            },
        );
        assert_eq!(w.battle_check(9), BattleOutcome::AttackBuilding(7));
        let _ = w.switch_pending(9);
        assert_eq!(w.battle_check(9), BattleOutcome::None);
        let f = w.figure(9).unwrap();
        assert_eq!(f.job.id, JobId::WALK_TO_ATTACK_BUILDING);
        assert_eq!(f.next_job.flags & job_flags::MANUAL_JOB_CHANGE, 0);
    }

    /// A building ordered down by its own player keeps its owner word through the sink window
    /// (RTS-01-105: the engine's fall never writes it), but its own soldiers never turn on it: a
    /// fallen building (life 0) is no target for the scan, whoever held it.
    #[test]
    fn a_building_the_player_destroys_is_not_attacked_by_the_players_own_soldiers() {
        use crate::rts::construction::BuildingRecord;
        let mut w = world();
        w.handlers
            .spells
            .set_race_flags(PLAYER, crate::race::flags::ATTACKS_BUILDINGS);
        w.insert(9, figure(1, PLAYER, 20, 20));
        w.rts.records.insert(
            7,
            BuildingRecord {
                cell: Cell::new(26, 20),
                owner: 1,
                kind: 1,
                health: 5,
                ..BuildingRecord::default()
            },
        );
        assert_eq!(w.battle_pick_building(9), None, "own and standing");
        assert!(w.destroy_own_building(1, 7));
        assert_eq!(w.battle_pick_building(9), None, "own and falling");
        // The same building of an enemy: a hostile soldier takes it while it stands, not once
        // it has fallen.
        w.rts.records.insert(
            8,
            BuildingRecord {
                cell: Cell::new(26, 21),
                owner: 2,
                kind: 1,
                health: 5,
                ..BuildingRecord::default()
            },
        );
        assert_eq!(w.battle_pick_building(9), Some(8));
        w.crush_building(8);
        assert_eq!(w.battle_pick_building(9), None, "an enemy's fallen one");
    }

    /// RACE-01-10's friendly branch (0x0075E491 at 0x0075E5A2) and the decision's second
    /// may-move grant (`+0x129E4`, COMBAT-01-40 item 1): a warrior that perceives a **damaged**
    /// building of its own side, whose entry carries a hostile figure in job 40, walks at that
    /// figure even though its own hate table knows nothing (the area scan finds the figure, the
    /// grant lets the decision move). A whole building, an enemy's building and a crew figure that
    /// is not in job 40 grant nothing.
    #[test]
    fn a_warrior_answers_the_attacker_of_its_damaged_building() {
        use crate::rts::construction::BuildingRecord;
        let mut w = world();
        // The warrior of the player's side, out of blow reach of the attacker (a warrior kind,
        // 0x005C1510: only kinds 9..=12 may move on the decision).
        let mut warrior = figure(1, PLAYER, 20, 20);
        warrior.job.task = crate::figure::KIND_UNIT;
        w.insert(9, warrior);
        // A building of its own side, damaged (3 of 10), with one entry at (23,20) claimed by
        // figure 7 - the attacker, in job 40 on this very building.
        let mut carried = vec![0u8; 4];
        carried.extend_from_slice(&1u16.to_le_bytes());
        carried.extend_from_slice(&[23, 0, 20, 0, 0, 7, 0]);
        carried.extend_from_slice(&[0u8; 8]);
        carried.extend_from_slice(&[0u8; 4]);
        w.rts.records.insert(
            5,
            BuildingRecord {
                cell: Cell::new(22, 20),
                owner: 1,
                race: PLAYER,
                kind: 1,
                health: 3,
                life_current_max: 10,
                life_max: 10,
                carried,
                ..BuildingRecord::default()
            },
        );
        let mut attacker = figure(2, BEAST, 23, 20);
        attacker.job.id = JobId::HIT_TARGET;
        attacker.job.target = crate::job::JobTarget {
            kind: 2,
            index: 5,
            x: 22,
            y: 20,
        };
        w.insert(7, attacker);
        assert_eq!(
            w.building_defenders(9),
            vec![7],
            "the attacker of the building"
        );
        assert_eq!(
            w.battle_check(9),
            BattleOutcome::Hunt(7),
            "it answers the attack"
        );
        // The same building whole: no defenders, and the warrior stands down (the grant is the
        // damaged building's alone).
        let mut w = world();
        let mut warrior = figure(1, PLAYER, 20, 20);
        warrior.job.task = crate::figure::KIND_UNIT;
        w.insert(9, warrior);
        w.rts.records.insert(
            5,
            BuildingRecord {
                cell: Cell::new(22, 20),
                owner: 1,
                race: PLAYER,
                kind: 1,
                health: 10,
                life_current_max: 10,
                life_max: 10,
                carried: {
                    let mut c = vec![0u8; 4];
                    c.extend_from_slice(&1u16.to_le_bytes());
                    c.extend_from_slice(&[23, 0, 20, 0, 0, 7, 0]);
                    c.extend_from_slice(&[0u8; 8]);
                    c.extend_from_slice(&[0u8; 4]);
                    c
                },
                ..BuildingRecord::default()
            },
        );
        let mut attacker = figure(2, BEAST, 23, 20);
        attacker.job.id = JobId::HIT_TARGET;
        attacker.job.target = crate::job::JobTarget {
            kind: 2,
            index: 5,
            x: 22,
            y: 20,
        };
        w.insert(7, attacker);
        assert!(w.building_defenders(9).is_empty(), "a whole building");
        // The last look stored the visible beast (0x007635D3), so a candidate exists and the
        // warrior stands down instead of walking at it.
        w.tick = 9;
        w.sight_pass();
        assert_eq!(w.battle_check(9), BattleOutcome::StandDown);
        // A crew figure that is not in job 40 is no attacker.
        let mut w = world();
        let mut warrior = figure(1, PLAYER, 20, 20);
        warrior.job.task = crate::figure::KIND_UNIT;
        w.insert(9, warrior);
        w.rts.records.insert(
            5,
            BuildingRecord {
                cell: Cell::new(22, 20),
                owner: 1,
                race: PLAYER,
                kind: 1,
                health: 3,
                life_current_max: 10,
                life_max: 10,
                carried: {
                    let mut c = vec![0u8; 4];
                    c.extend_from_slice(&1u16.to_le_bytes());
                    c.extend_from_slice(&[23, 0, 20, 0, 0, 7, 0]);
                    c.extend_from_slice(&[0u8; 8]);
                    c.extend_from_slice(&[0u8; 4]);
                    c
                },
                ..BuildingRecord::default()
            },
        );
        w.insert(7, figure(2, BEAST, 23, 20));
        assert!(w.building_defenders(9).is_empty(), "not in job 40");
    }

    /// The friendly test (0x006DA420) behind `building_defenders`: two set owners of
    /// different player clan bytes (+0x14E) are never friendly, whatever the race relation;
    /// a same-owner building of a hostile race is not friendly either, because the owner word
    /// is not itself the test - the relation must still rank above 0. A team-mate's building
    /// (another owner, the same clan byte) of a friendly race is friendly.
    #[test]
    fn the_friendly_test_gates_on_the_clan_byte_then_the_relation() {
        use crate::rts::construction::BuildingRecord;
        let defenders = |owner: u16, race: u8, team: Option<u8>| -> Vec<u16> {
            let mut w = world();
            if let Some(byte) = team {
                w.set_clan(owner, byte);
            }
            let mut warrior = figure(1, PLAYER, 20, 20);
            warrior.job.task = crate::figure::KIND_UNIT;
            w.insert(9, warrior);
            let mut carried = vec![0u8; 4];
            carried.extend_from_slice(&1u16.to_le_bytes());
            carried.extend_from_slice(&[23, 0, 20, 0, 0, 7, 0]);
            carried.extend_from_slice(&[0u8; 8]);
            carried.extend_from_slice(&[0u8; 4]);
            w.rts.records.insert(
                5,
                BuildingRecord {
                    cell: Cell::new(22, 20),
                    owner,
                    race,
                    kind: 1,
                    health: 3,
                    life_current_max: 10,
                    life_max: 10,
                    carried,
                    ..BuildingRecord::default()
                },
            );
            let mut attacker = figure(0, BEAST, 23, 20);
            attacker.job.id = JobId::HIT_TARGET;
            attacker.job.target = crate::job::JobTarget {
                kind: 2,
                index: 5,
                x: 22,
                y: 20,
            };
            w.insert(7, attacker);
            w.building_defenders(9)
        };
        // Same owner, hostile race: no defenders (before, the owner word alone passed).
        assert!(
            defenders(1, BEAST, None).is_empty(),
            "its own owner's building of a hostile race is no friend"
        );
        // Another owner, its own clan byte, friendly race: the clan gate refuses it (before,
        // the relation alone passed).
        assert!(
            defenders(2, PLAYER, None).is_empty(),
            "another clan's building is no friend"
        );
        // Another owner on the same team byte, friendly race: a friend.
        assert_eq!(
            defenders(2, PLAYER, Some(1)),
            vec![7],
            "a team-mate's building is a friend"
        );
        // Another owner on the same team byte, hostile race: the relation refuses it.
        assert!(
            defenders(2, BEAST, Some(1)).is_empty(),
            "a team-mate's building of a hostile race is no friend"
        );
    }

    /// The siege aura's kind arms read the same pair of tests (SPELL-01-33, `building_sides`):
    /// kind 1 takes only a **friendly** building - a neutral relation is neither friendly nor
    /// hostile, and the old `!hostile` took it - and kind 2 only a hostile one.
    #[test]
    fn the_siege_auras_sides_are_the_mirror_gate_and_the_relation() {
        use crate::rts::construction::BuildingRecord;
        let sides = |owner: u16, race: u8, team: Option<u8>| -> Option<(bool, bool)> {
            let mut w = world();
            if let Some(byte) = team {
                w.set_clan(owner, byte);
            }
            w.insert(9, figure(1, PLAYER, 20, 20));
            w.rts.records.insert(
                5,
                BuildingRecord {
                    cell: Cell::new(22, 20),
                    owner,
                    race,
                    kind: 1,
                    health: 3,
                    life_current_max: 10,
                    life_max: 10,
                    ..BuildingRecord::default()
                },
            );
            w.building_sides(9, 5)
        };
        assert_eq!(sides(1, PLAYER, None), Some((true, false)), "own race");
        assert_eq!(
            sides(1, BEAST, None),
            Some((false, true)),
            "its own owner's building of a hostile race is no friend"
        );
        assert_eq!(
            sides(2, PLAYER, None),
            Some((false, true)),
            "another clan's building is hostile whatever its race"
        );
        assert_eq!(
            sides(2, PLAYER, Some(1)),
            Some((true, false)),
            "a team-mate's building of a friendly race is a friend"
        );
        assert_eq!(
            sides(2, BEAST, Some(1)),
            Some((false, true)),
            "a team-mate's building of a hostile race is hostile"
        );
        // A race the relation table does not name is neutral: neither arm takes it (kind 1 used
        // to, because it only asked "not hostile").
        assert_eq!(sides(0, 200, None), Some((false, false)), "neutral");
    }

    /// The battle check's civilian gate is the engine's `IsCivilian` (0x00679CC0): kind 2
    /// only. A gathering worker (kind 3) passes the enemy-building and monument picks as the
    /// engine's does; a plain worker (kind 2) does not.
    #[test]
    fn only_a_plain_worker_is_no_candidate_for_a_building_or_a_stone() {
        use crate::rts::construction::BuildingRecord;
        let mut w = world();
        w.handlers
            .spells
            .set_race_flags(PLAYER, crate::race::flags::ATTACKS_BUILDINGS);
        let mut checker = swordsman();
        checker.job.task = crate::rts::task::WOODCUTTER;
        w.insert(9, checker);
        w.rts.records.insert(
            8,
            BuildingRecord {
                cell: Cell::new(26, 21),
                owner: 2,
                kind: 1,
                health: 5,
                ..BuildingRecord::default()
            },
        );
        w.rts.monuments.insert(7, held_stone(7, Cell::new(26, 20)));
        assert_eq!(
            w.battle_pick_building(9),
            Some(8),
            "a woodcutter passes the building gate"
        );
        assert_eq!(
            w.battle_pick_monument(9),
            Some(7),
            "a woodcutter passes the stone gate"
        );
        w.figure_mut(9).unwrap().job.task = crate::rts::task::WORKER;
        assert_eq!(
            w.battle_pick_building(9),
            None,
            "a plain worker is a civilian"
        );
        assert_eq!(
            w.battle_pick_monument(9),
            None,
            "a plain worker is a civilian"
        );
        assert!(crate::rts::engine_is_civilian(2));
        assert!(!crate::rts::engine_is_civilian(3));
        assert!(!crate::rts::engine_is_civilian(0));
    }

    /// RTS-01-66: with no figure and no building to fight, an ordinary melee figure of a
    /// building-attacking race hits a hostile claimed monument it perceives (job 8); its own
    /// player's stone, an unclaimed one and one drained to 0 are no targets.
    #[test]
    fn a_figure_with_no_other_target_attacks_a_hostile_held_monument() {
        use crate::rts::objects::SpecialObject;
        use crate::rts::Monument;
        let mut w = world();
        w.handlers
            .spells
            .set_race_flags(PLAYER, crate::race::flags::ATTACKS_BUILDINGS);
        w.insert(9, swordsman());
        let mut m = Monument::placed(&SpecialObject {
            id: 7,
            kind: 0x303,
            cell: Cell::new(26, 20),
            angle: 0,
            capacity: 1,
        });
        m.owner = 2;
        m.power = 40;
        m.power_max = 60;
        w.rts.monuments.insert(7, m);
        assert_eq!(w.battle_pick_monument(9), Some(7));
        assert_eq!(w.battle_check(9), BattleOutcome::AttackMonument(7));
        assert_eq!(
            w.figure(9).map(|f| f.next_job.id),
            Some(JobId::WALK_TO_ATTACK_MONUMENT),
            "the stone's attack is job 8"
        );
        // Drained to 0 power: it takes no blow, so it is no target.
        w.rts.monuments.get_mut(&7).unwrap().power = 0;
        assert_eq!(w.battle_pick_monument(9), None);
        w.rts.monuments.get_mut(&7).unwrap().power = 40;
        // The checker's own player's stone and an unclaimed one.
        w.rts.monuments.get_mut(&7).unwrap().owner = 1;
        assert_eq!(w.battle_pick_monument(9), None);
        w.rts.monuments.get_mut(&7).unwrap().owner = 0;
        assert_eq!(w.battle_pick_monument(9), None);
        // No race bit is asked (the building pass's bit 5 is not the stone's). The scan asks no
        // formation state either (RTS-01-118: the exclusion is the battle hook's, FIG-JOB-T3), so
        // an Attack wave member on its formation slot can pick the stone and job 8 follows.
        w.rts.monuments.get_mut(&7).unwrap().owner = 2;
        w.handlers.spells.set_race_flags(PLAYER, 0);
        assert_eq!(w.battle_pick_monument(9), Some(7));
        w.figure_mut(9).unwrap().formation = 3;
        assert_eq!(w.battle_pick_monument(9), Some(7));
    }

    /// The stone scan's checker: a figure with a blade, so one of its action slots is a blow.
    fn swordsman() -> Figure {
        let mut f = figure(1, PLAYER, 20, 20);
        f.melee.min_damage = 1;
        f.melee.max_damage = 3;
        f
    }

    /// SPELL-01-50: the scan runs for a blow **slot**, not for the job's current
    /// action. A figure with only a bow or only spells holds none; one with a blade and a bow
    /// picks the stone even while its job record names the shot; a second one-handed weapon is a
    /// blow of its own.
    #[test]
    fn the_stone_scan_asks_for_a_blow_slot_not_the_current_action() {
        let mut w = world();
        w.rts.monuments.insert(7, held_stone(7, Cell::new(26, 20)));
        let mut archer = figure(1, PLAYER, 20, 20);
        archer.shoots = true;
        w.insert(9, archer);
        assert_eq!(w.battle_pick_monument(9), None, "a bow alone");
        w.figure_mut(9).unwrap().shoots = false;
        assert_eq!(w.battle_pick_monument(9), None, "no weapon slot at all");
        let f = w.figure_mut(9).unwrap();
        f.shoots = true;
        f.melee.max_damage = 3;
        f.job.action_type = crate::figure::RANGED_ACTION;
        assert_eq!(w.battle_pick_monument(9), Some(7), "blade and bow");
        let f = w.figure_mut(9).unwrap();
        f.melee.max_damage = 0;
        f.dual_wields = true;
        assert_eq!(w.battle_pick_monument(9), Some(7), "the off-hand blow");
    }

    /// A hostile held stone of another player, with power: the battle scan's target shape.
    fn held_stone(id: u16, cell: Cell) -> crate::rts::Monument {
        use crate::rts::objects::SpecialObject;
        let mut m = crate::rts::Monument::placed(&SpecialObject {
            id,
            kind: 0x303,
            cell,
            angle: 0,
            capacity: 1,
        });
        m.owner = 2;
        m.power = 40;
        m.power_max = 60;
        m
    }

    /// RTS-01-118: the stone scan runs when the check found **no enemy candidate** - a figure with
    /// nothing to fight attacks a hostile held stone in view (job 8, RTS-01-66).
    #[test]
    fn a_stone_is_picked_when_no_enemy_figure_is_around() {
        let mut w = world();
        w.insert(9, swordsman());
        w.rts.monuments.insert(7, held_stone(7, Cell::new(26, 20)));
        assert_eq!(w.battle_pick_monument(9), Some(7));
        assert_eq!(w.battle_check(9), BattleOutcome::AttackMonument(7));
        assert_eq!(
            w.figure(9).map(|f| f.next_job.id),
            Some(JobId::WALK_TO_ATTACK_MONUMENT)
        );
    }

    /// RTS-01-118: the scan's gate is the empty enemy list (AI +0x1FA0, the `Enemies.iLength` of
    /// the AI's dump 0x006C9979). A figure that perceives an enemy fights it, never the stone -
    /// the engine's block after a melee slot copies the stone over a **spell or object** pick only.
    #[test]
    fn a_figure_with_an_enemy_fights_the_enemy_not_the_stone() {
        let mut w = world();
        w.insert(9, figure(1, PLAYER, 20, 20));
        w.insert(5, figure(0, BEAST, 21, 20));
        w.rts.monuments.insert(7, held_stone(7, Cell::new(26, 20)));
        // The last look stored the enemy in front (0x007635D3).
        w.tick = 9;
        w.sight_pass();
        assert_eq!(w.battle_check(9), BattleOutcome::Attack(5));
        let f = w.figure(9).unwrap();
        assert_eq!(f.job.id, JobId::HIT_TARGET);
        assert_eq!(f.job.target.kind, 1, "the figure, not the kind-3 stone");
        assert_eq!(f.job.target.index, 5);
    }

    /// RTS-01-118's -1 arm: a stone whose slot pick fails (0x006BBF70 finds no free slot,
    /// 0x006FED60 rejects a zero cell) is stored with cost -1 and **still wins the pick** - the
    /// flag the store forces is diagnostic (`bWaitAndSee` in the dump 0x006C9979). The dispatcher
    /// 0x006DEB30 then asks 0x006BBF70 for a slot itself and gives the figure its generic idle
    /// (RTS-01-110, round 26 orders26: ours no longer falls back to a standing place), so the
    /// decision starts no job 8.
    #[test]
    fn a_stone_with_no_free_slot_wins_the_pick_but_starts_no_attack() {
        let mut w = world();
        w.insert(9, swordsman());
        let at = Cell::new(26, 20);
        w.rts.monuments.insert(7, held_stone(7, at));
        // Every slot of the stone is another figure's: the slot list is its eight neighbours when
        // no footprint catalogue is loaded, and 0x006BBF70 skips a slot another figure holds.
        for d in 0..8u8 {
            let slot = at.step(crate::direction::Direction::new(d)).unwrap();
            let mut holder = figure(0, BEAST, 40, 40 + u16::from(d));
            holder.job.id = JobId::WALK_TO_ATTACK_MONUMENT;
            holder.job.target = crate::job::JobTarget {
                kind: 3,
                index: 7,
                x: 0,
                y: 0,
            };
            holder.job.walk_to = (slot.x, slot.y);
            w.insert(20 + u16::from(d), holder);
        }
        assert_eq!(w.monument_attack_spot(9, 7), None, "no free slot");
        assert_eq!(w.battle_pick_monument(9), Some(7), "the -1 record wins");
        assert_eq!(
            w.battle_check(9),
            BattleOutcome::None,
            "the dispatcher idles the figure instead of walking it to a standing place"
        );
        let f = w.figure(9).unwrap();
        assert_ne!(f.job.id, JobId::WALK_TO_ATTACK_MONUMENT);
        assert_ne!(f.next_job.id, JobId::WALK_TO_ATTACK_MONUMENT);
    }

    /// RTS-01-118: the cost is **one accumulator over the whole walk**, never reloaded. The
    /// engine's "best" is initialised to -1 once and never lowered (the disassembly has only its
    /// initialisation and its compare), so every kept stone's record overwrites the store and the
    /// **last kept stone** wins; the accumulator still decides the cost stored (stone 5 starts
    /// the walk, stone 7 multiplies on top of its value).
    #[test]
    fn the_stone_cost_carries_across_the_walk() {
        let mut w = world();
        w.insert(9, swordsman());
        // Ten cells off against two: the nearer stone is the second of the walk.
        w.rts.monuments.insert(5, held_stone(5, Cell::new(30, 20)));
        w.rts.monuments.insert(7, held_stone(7, Cell::new(22, 20)));
        assert_eq!(
            w.battle_pick_monument(9),
            Some(7),
            "the last kept stone is stored"
        );
    }

    /// RTS-01-118: the shared store's id is cleared at the start of **every** figure's check
    /// (0x007631C9's call `0x0075E390(this + 0x12A00, 0, 0, (0, 0))`, instructions
    /// 0x0076333C..0x0076334F writes type 0, id 0 and the zero cell), so a stone another figure
    /// saw in its own check closes nothing here: the swordsman with no stone in view still
    /// attacks the ordinary building. **Retired half:** the old test expected the stone's id to
    /// stay in the store for the session and keep every later melee figure off ordinary
    /// buildings; that rested on the decompiler dropping the `this` of the reset's call. What
    /// stays is the effect within ONE check: a stone this check's scan kept closes the building
    /// pass to the defence kinds of 0x006C71B0 (a cheaper tower replaces the stone), and a scout
    /// (AI bit 0x40) takes only defences from the start.
    #[test]
    fn a_seen_stone_leaves_only_towers_to_the_building_pass() {
        use crate::rts::construction::BuildingRecord;
        let mut w = world();
        w.handlers
            .spells
            .set_race_flags(PLAYER, crate::race::flags::ATTACKS_BUILDINGS);
        let building = |x: u16, kind: u8| BuildingRecord {
            cell: Cell::new(x, 20),
            owner: 2,
            kind,
            health: 5,
            ..BuildingRecord::default()
        };
        w.insert(9, swordsman());
        w.rts.records.insert(1, building(26, 1));
        assert_eq!(w.battle_check(9), BattleOutcome::AttackBuilding(1));
        // Another figure, far from here, sees a hostile stone in its own check.
        let mut other = swordsman();
        other.cell = Cell::new(60, 60);
        w.insert(10, other);
        w.rts.monuments.insert(7, held_stone(7, Cell::new(63, 60)));
        assert_eq!(w.battle_check(10), BattleOutcome::AttackMonument(7));
        // The swordsman's next check starts from a cleared store: no stone in its view, the
        // ordinary building is attacked as before (the retired half expected the opposite).
        w.insert(9, swordsman());
        assert_eq!(w.battle_check(9), BattleOutcome::AttackBuilding(1));
        // Within ONE check the stone the scan kept does close ordinary buildings: a hostile stone
        // here that cannot be stood beside (all eight slots taken) leaves cost -1, and the tower
        // (0x0D, a defence kind of 0x006C71B0) farther off replaces it, while building 1 stays
        // out of the pass.
        let at = Cell::new(24, 20);
        w.rts.monuments.insert(8, held_stone(8, at));
        for d in 0..8u8 {
            let slot = at.step(crate::direction::Direction::new(d)).unwrap();
            let mut holder = figure(0, BEAST, 40, 40 + u16::from(d));
            holder.job.id = JobId::WALK_TO_ATTACK_MONUMENT;
            holder.job.target = crate::job::JobTarget {
                kind: 3,
                index: 8,
                x: 0,
                y: 0,
            };
            holder.job.walk_to = (slot.x, slot.y);
            w.insert(20 + u16::from(d), holder);
        }
        w.rts.records.insert(2, building(30, 0x0D));
        w.insert(9, swordsman());
        assert_eq!(w.battle_check(9), BattleOutcome::AttackBuilding(2));
        // The scout takes only defences from the start.
        w.rts.monuments.remove(&8);
        w.rts.records.remove(&2);
        let mut scout = swordsman();
        scout.ai_flags = crate::ai::ai_flags::SCOUT;
        w.insert(9, scout);
        assert!(!matches!(
            w.battle_check(9),
            BattleOutcome::AttackBuilding(_)
        ));
    }

    /// RTS-01-118: a stone in view is cheaper than a tower beside the figure (at most 80 against at
    /// least 200), but one without a standing place costs -1 and the tower replaces it.
    #[test]
    fn a_tower_replaces_a_stone_that_cannot_be_reached() {
        use crate::rts::construction::BuildingRecord;
        let mut w = world();
        w.handlers
            .spells
            .set_race_flags(PLAYER, crate::race::flags::ATTACKS_BUILDINGS);
        w.insert(9, swordsman());
        w.rts.records.insert(
            2,
            BuildingRecord {
                cell: Cell::new(21, 20),
                owner: 2,
                kind: 0x0D,
                health: 5,
                ..BuildingRecord::default()
            },
        );
        let at = Cell::new(26, 20);
        w.rts.monuments.insert(7, held_stone(7, at));
        assert_eq!(w.battle_check(9), BattleOutcome::AttackMonument(7));
        for d in 0..8u8 {
            let slot = at.step(crate::direction::Direction::new(d)).unwrap();
            let mut holder = figure(0, BEAST, 40, 40 + u16::from(d));
            holder.job.id = JobId::WALK_TO_ATTACK_MONUMENT;
            holder.job.target = crate::job::JobTarget {
                kind: 3,
                index: 7,
                x: 0,
                y: 0,
            };
            holder.job.walk_to = (slot.x, slot.y);
            w.insert(20 + u16::from(d), holder);
        }
        w.insert(9, swordsman());
        assert_eq!(w.battle_check(9), BattleOutcome::AttackBuilding(2));
    }

    /// RTS-01-118: a stone picked in one check is not attacked by a later one once the scan no
    /// longer keeps it - the check's reset (0x007631C9) zeroes the stored cost, which 0x0075AECF
    /// then reads as "no action".
    #[test]
    fn a_stone_picked_before_is_left_once_it_is_ours_or_out_of_sight() {
        let mut w = world();
        w.insert(9, swordsman());
        w.rts.monuments.insert(7, held_stone(7, Cell::new(26, 20)));
        assert_eq!(w.battle_pick_monument(9), Some(7));
        w.rts.monuments.get_mut(&7).unwrap().owner = 1;
        assert_eq!(w.battle_pick_monument(9), None, "the player's own stone");
        assert_ne!(w.battle_check(9), BattleOutcome::AttackMonument(7));
        w.rts.monuments.get_mut(&7).unwrap().owner = 2;
        w.rts.monuments.get_mut(&7).unwrap().cell = Cell::new(60, 20);
        assert_eq!(w.battle_pick_monument(9), None, "out of sight");
    }

    /// RACE-01-10's melee arm (0x75DA9B, 0x006D9EC0): a building whose entry cells are all taken
    /// by other figures is not attacked; the area-spell arm (`allow_occupied`) still finds the
    /// nearest cell.
    #[test]
    fn a_building_with_every_entry_taken_is_not_a_melee_target() {
        use crate::rts::construction::BuildingRecord;
        let mut w = world();
        w.handlers
            .spells
            .set_race_flags(PLAYER, crate::race::flags::ATTACKS_BUILDINGS);
        w.insert(9, figure(1, PLAYER, 20, 20));
        // The saved entry list: a head of 4 bytes, `u16 n`, then 7-byte entries `{x, y, side, 0, 0}`.
        let mut carried = vec![0u8; 4];
        carried.extend_from_slice(&2u16.to_le_bytes());
        for (x, y) in [(26u16, 20u16), (27, 21)] {
            carried.extend_from_slice(&x.to_le_bytes());
            carried.extend_from_slice(&y.to_le_bytes());
            carried.extend_from_slice(&[4, 0, 0]);
        }
        w.rts.records.insert(
            7,
            BuildingRecord {
                cell: Cell::new(28, 20),
                owner: 2,
                kind: 1,
                health: 5,
                carried,
                ..BuildingRecord::default()
            },
        );
        assert_eq!(w.battle_pick_building(9), Some(7));
        // Another figure takes the first entry: a claim (0x006E4240), not a body on the cell.
        let mut claimant = figure(2, 2, 20, 21);
        claimant.job.target = crate::job::JobTarget {
            kind: 2,
            index: 7,
            x: 0,
            y: 0,
        };
        w.insert(10, claimant.clone());
        w.insert(11, claimant);
        assert_eq!(w.claim_entry(7, 10), Some(Cell::new(26, 20)));
        assert_eq!(
            w.battle_pick_building(9),
            Some(7),
            "one entry is still free"
        );
        assert_eq!(w.claim_entry(7, 11), Some(Cell::new(27, 21)));
        assert_eq!(w.battle_pick_building(9), None, "both entries are claimed");
        assert_eq!(
            w.nearest_entry_cell(7, 9, true),
            Some(Some(Cell::new(26, 20))),
            "the area arm may use a claimed entry"
        );
        assert_eq!(
            w.nearest_entry_cell(7, 10, false),
            Some(Some(Cell::new(26, 20))),
            "an entry is free to its own claimant"
        );
        // The claimer leaves the building: its claim reads as free again.
        w.figure_mut(10).unwrap().job.target = crate::job::JobTarget::default();
        assert_eq!(w.battle_pick_building(9), Some(7), "a left entry is free");
        // The saved vector carries the word too.
        let carried = &w.rts.records[&7].carried;
        assert_eq!(&carried[6 + 5..6 + 7], &10u16.to_le_bytes());
        assert_eq!(
            &carried[6 + 7 + 5..6 + 7 + 7],
            &11u16.to_le_bytes(),
            "the second claim's word is in the vector as well"
        );
        // The engine clears a word when its figure leaves (0x006DA9C0); ours runs that once a
        // tick: the ended claim goes and its word reads 0, the live one stays.
        w.entry_claims_pass();
        assert_eq!(
            &w.rts.records[&7].carried[6 + 5..6 + 7],
            &0u16.to_le_bytes(),
            "an ended claim's word is cleared"
        );
        assert_eq!(
            &w.rts.records[&7].carried[6 + 7 + 5..6 + 7 + 7],
            &11u16.to_le_bytes()
        );
        assert_eq!(
            w.rts.entry_claims.keys().copied().collect::<Vec<_>>(),
            vec![(7, 27, 21)],
            "only the live claim is left"
        );
    }

    /// SAVE-01-T56 / SAV-08: a building placed in play has no stored entry vector; once one of the
    /// cells the engine lists at placement (0x006D7380) is claimed, the record's own bytes carry
    /// the vector with the claim in its word (0x006C84C0), so the save's chunk `0x0A` does.
    #[test]
    fn a_placed_building_writes_its_entry_vector_once_an_entry_is_claimed() {
        use crate::footprint::{BuildingShape, FootprintCatalog};
        use crate::rts::construction::BuildingRecord;
        let mut w = world();
        let mut catalog = FootprintCatalog::default();
        // A square outline 4 cells wide (16.16 cell units): field cells around it, the anchor
        // (0, 0) in the middle.
        let c = 2 * 65536;
        let mut shape = BuildingShape {
            valid: true,
            ..BuildingShape::default()
        };
        shape.outlines[0] = vec![(-c, -c), (c, -c), (c, c), (-c, c)];
        catalog.buildings.insert(1, shape);
        w.rts.footprints = Some(std::sync::Arc::new(catalog));
        w.rts.records.insert(
            7,
            BuildingRecord {
                cell: Cell::new(30, 30),
                owner: 2,
                kind: 1,
                health: 5,
                ..BuildingRecord::default()
            },
        );
        assert!(w.rts.records[&7].carried.is_empty(), "no vector, no claim");
        let entry = w
            .building_entry_cells(7)
            .and_then(|cells| cells.first().copied())
            .expect("the placement lists entry cells");
        let mut claimant = figure(2, 2, 20, 21);
        claimant.job.target = crate::job::JobTarget {
            kind: 2,
            index: 7,
            x: 0,
            y: 0,
        };
        w.insert(10, claimant);
        w.set_entry_claim(7, entry.cell, 10);
        let saved = &w.rts.records[&7].carried;
        let n = saved
            .get(4..6)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .unwrap_or(0);
        let mut found = None;
        for k in 0..usize::from(n) {
            let at = 6 + k * 7;
            let Some(e) = saved.get(at..at + 7) else {
                break;
            };
            let cell = (
                u16::from_le_bytes([e[0], e[1]]),
                u16::from_le_bytes([e[2], e[3]]),
            );
            if cell == (entry.cell.x, entry.cell.y) {
                found = Some(u16::from_le_bytes([e[5], e[6]]));
            }
        }
        assert_eq!(found, Some(10), "the claim rides in the entry's word");
        assert_eq!(
            w.rts.entry_claims.get(&(7, entry.cell.x, entry.cell.y)),
            Some(&10)
        );
    }

    // ---- audit P1 differential: the indexed battle scan against the whole-table
    // reference (`CandidateSource::Linear`, the scan as it was before the figure index).

    /// A tiny seeded LCG (the test's own, so the worlds are the same everywhere).
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) as u32
        }

        fn below(&mut self, n: u32) -> u32 {
            self.next() % n
        }

        fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
            &xs[self.below(xs.len() as u32) as usize]
        }
    }

    /// A seeded world of `n` figures on a 96-wide grid: mixed parties and kinds, edge and
    /// off-grid cells, dead/reserved/VIP/tower marks, hate tables, hunt/hit jobs aimed at
    /// random figures, pets with masters and defensive followers - the shapes the three
    /// candidate arms read.
    fn random_battle_world(seed: u64, n: u16) -> World {
        let jobs = JobTable::from_millis(&[
            (JobId::WARRIOR_NOTHING, 500),
            (JobId::HIT_TARGET, 1300),
            (JobId::HUNT_TARGET, 500),
        ]);
        let mut w = World::new(MapGrid::flat(96), jobs);
        w.set_battle_rules(rules());
        let mut rng = Lcg(seed);
        for id in 1..=n {
            let (x, y) = match rng.below(20) {
                0 => (0, rng.below(96) as u16),
                1 => (95, rng.below(96) as u16),
                2 => (rng.below(96) as u16, 0),
                3 => (rng.below(96) as u16, 95),
                4 => ((90 + rng.below(25)) as u16, rng.below(96) as u16),
                _ => (rng.below(96) as u16, rng.below(96) as u16),
            };
            let owner = *rng.pick(&[0u16, 1, 2, 1, 2]);
            let race = *rng.pick(&[PLAYER, BEAST]);
            let mut f = figure(owner, race, x, y);
            f.job.task = *rng.pick(&[0u8, 9, 10, 11, 12, 17]);
            match rng.below(24) {
                0 => f.flags |= figure_flags::DEAD,
                1 => f.flags |= figure_flags::RESERVED_ONLY,
                2 => f.flags |= figure_flags::VIP,
                3 => f.flags |= figure_flags::TOWER,
                4 => f.flags |= figure_flags::AGGROED,
                5 => f.flags |= figure_flags::AGGROED | figure_flags::FOLLOW,
                _ => {}
            }
            if rng.below(3) == 0 {
                f.flags |= figure_flags::AGGROED;
            }
            f.melee.max_range = 1 + rng.below(3) as u16;
            if rng.below(4) == 0 {
                f.shoots = true;
                f.ranged.min_range = 1 + rng.below(3) as u16;
                f.ranged.max_range = f.ranged.min_range + rng.below(6) as u16;
            }
            if rng.below(6) == 0 && id > 1 {
                f.master = 1 + rng.below(u32::from(id - 1)) as u16;
            }
            if rng.below(8) == 0 {
                f.role = crate::stance::FollowerRole::Defensive;
            }
            match rng.below(6) {
                0 => {
                    f.job.id = JobId::HUNT_TARGET;
                    f.job.target.kind = 1;
                    f.job.target.index = rng.below(u32::from(n) + 2) as u16;
                }
                1 => {
                    f.job.id = JobId::HIT_TARGET;
                    f.job.target.kind = 1;
                    f.job.target.index = rng.below(u32::from(n) + 2) as u16;
                }
                2 => {
                    f.job.target.kind = 1;
                    f.job.target.index = rng.below(u32::from(n) + 2) as u16;
                }
                _ => {}
            }
            for slot in 0..3 {
                if rng.below(2) == 0 {
                    continue;
                }
                f.hate[slot] = HateEntry {
                    figure: rng.below(u32::from(n) + 3) as u16,
                    aggro: *rng.pick(&[0u16, 500, 9999, 10001, 12000]),
                    hate: *rng.pick(&[0u16, 1, 40, 100]),
                };
            }
            if rng.below(29) == 0 {
                f.owner = 0xFFFF;
            }
            w.insert(id, f);
        }
        w
    }

    /// One checker through both scans: pick, may-hunt word and candidate list (in order)
    /// must be identical.
    fn assert_scan_matches(w: &World, checker: u16, except: Option<u16>, ctx: &str) {
        let figures = crate::figure_index::take_for(w);
        assert_eq!(
            w.weapon_pick(checker, except, &CandidateSource::Indexed(&figures)),
            w.weapon_pick(checker, except, &CandidateSource::Linear),
            "{ctx}: checker {checker}, except {except:?}"
        );
    }

    #[test]
    fn the_indexed_battle_scan_matches_the_linear_scan_on_random_worlds() {
        for seed in [1u64, 7, 42, 1234, 98765] {
            let mut w = random_battle_world(seed, 220);
            let ids: Vec<u16> = w.figures().map(|(i, _)| i).collect();
            for &checker in &ids {
                assert_scan_matches(&w, checker, None, "fresh");
                if checker % 37 == 0 {
                    assert_scan_matches(&w, checker, Some(ids[0]), "fresh-except");
                }
            }
            // Mutations between scans (a move, a death, an insert, a removal): the
            // cached index must notice instead of answering from stale buckets.
            for &id in ids.iter().step_by(11) {
                if let Some(f) = w.figure_mut(id) {
                    f.cell = Cell::new((id * 7) % 96, (id * 13) % 96);
                }
            }
            for &id in ids.iter().step_by(23) {
                if let Some(f) = w.figure_mut(id) {
                    f.flags |= figure_flags::DEAD;
                }
            }
            let mut extra = figure(1, PLAYER, 48, 48);
            extra.flags |= figure_flags::AGGROED;
            w.insert(900, extra);
            w.take_figure(ids[5]);
            for &checker in &ids {
                assert_scan_matches(&w, checker, None, "mutated");
            }
            assert_scan_matches(&w, 900, None, "mutated-inserted");
        }
        // One larger world, every checker.
        let w = random_battle_world(777, 600);
        for (checker, _) in w.figures() {
            assert_scan_matches(&w, checker, None, "large");
        }
    }

    /// A dense stationary battle for the timed comparison: `n` fighting figures scattered
    /// over a 256-wide map, half of each party, warriors with hate tables.
    fn bench_world(n: u16) -> World {
        let jobs = JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500)]);
        let mut w = World::new(MapGrid::flat(256), jobs);
        w.set_battle_rules(rules());
        let mut rng = Lcg(4242);
        for i in 1..=n {
            let x = ((u32::from(i) * 37 + rng.below(11)) % 256) as u16;
            let y = ((u32::from(i) * 91 + rng.below(11)) % 256) as u16;
            let (owner, race) = if i % 2 == 0 { (1, PLAYER) } else { (2, BEAST) };
            let mut f = figure(owner, race, x, y);
            f.job.task = crate::figure::KIND_UNIT;
            f.flags |= figure_flags::AGGROED;
            for slot in 0..3 {
                f.hate[slot] = HateEntry {
                    figure: 1 + rng.below(u32::from(n)) as u16,
                    aggro: 12000,
                    hate: 50,
                };
            }
            w.insert(i, f);
        }
        w
    }

    /// Old vs new per pass (one battle scan per figure) at 400 and 1,000 figures. Timed,
    /// not asserted on a number: the assertion is only indexed < linear.
    #[test]
    #[ignore = "heavy: timed old-vs-new comparison; run with --ignored --nocapture"]
    fn battle_index_bench_prints_old_vs_new_per_pass() {
        use std::time::Instant;
        for n in [400u16, 1000] {
            let w = bench_world(n);
            let ids: Vec<u16> = w.figures().map(|(i, _)| i).collect();
            // Warm the cache, then time whole passes.
            let mut sink: Vec<(u16, AttackKind)> = Vec::new();
            let _ = w.battle_pick_action(ids[0]);
            let reps = 20u32;
            let t0 = Instant::now();
            for _ in 0..reps {
                for &id in &ids {
                    sink.extend(w.weapon_pick(id, None, &CandidateSource::Linear).0);
                }
            }
            let old = t0.elapsed();
            let t0 = Instant::now();
            for _ in 0..reps {
                for &id in &ids {
                    sink.extend(w.battle_pick_action(id));
                }
            }
            let new = t0.elapsed();
            println!(
                "battle scan n={n}: linear {:.2} ms/pass, indexed {:.2} ms/pass ({reps} passes timed)",
                old.as_secs_f64() * 1e3 / f64::from(reps),
                new.as_secs_f64() * 1e3 / f64::from(reps),
            );
            assert!(
                new < old,
                "indexed {new:?} not faster than linear {old:?} at n={n}"
            );
        }
    }
}

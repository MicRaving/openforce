// SPDX-License-Identifier: GPL-3.0-or-later
//! Building upgrades (RTS-01-37): the chunk-2036 table, command `0xFA6` and what a finished
//! upgrade does.
//!
//! The engine keeps one upgrade list per player (`+0x165`, `{u16 id, u8 flag}` entries:
//! 0x006a4fb0 adds an id pending, 0x006a4fe0 sets its flag, 0x006a51a0 tests flag 1,
//! 0x006a5080 removes), and one countdown per building (the building tool box's map
//! `+0xcb2e`: `{u32 id | ticks << 16, u16 summons}`, 0x006d6f50 writes it, 0x006daef0
//! runs it down, 0x006d8c50 completes). Command `0xFA6` (0x00726f40 with its validator
//! 0x00726980) checks and pays, lists the id pending and starts the countdown.

use crate::figure::{figure_flags, Cell, Figure};
use crate::job::{job_flags, JobId, JobRecord};
use crate::rts::catalog::{
    SIEGE_CREATURES, SUMMON_LEVEL_FACTOR, SWARM_CREATURES, TITAN_CREATURES,
    UPGRADED_TITAN_LEVEL_FACTOR,
};
use crate::stats::AttributeId;

/// The upgrade is finished (list flag 1; 0x006a4fe0 at the completion).
pub const LEARNED: u8 = 1;
/// The upgrade is paid for and running (list flag 0; 0x006a4fb0 at the activation).
pub const PENDING: u8 = 0;

/// Rings 0..=20 of the building's sector searched by every upgrade summoner
/// (0x006f6dc9 / 0x006f6781 / 0x006f7599 -> 0x006cf130(0, 20) -> 0x0074e9a0).
const SUMMON_RINGS: u16 = 20;

/// A building's running upgrade: the id, the ticks left, and the summons stored at the
/// activation (`10 -` the owner's live swarm units of the race, 0x00726f40's third value).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuildingUpgrade {
    pub upgrade: u16,
    pub ticks: u16,
    pub summons: u8,
}

/// Why command `0xFA6` is refused (0x00726980, in the engine's order of its own tests).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpgradeError {
    /// No chunk-2036 row of that id.
    Unknown,
    /// The player is not in the game.
    NotAPlayer,
    /// The id is already on the player's list, pending or learned (0x006a5120).
    Held,
    /// The building is not the player's.
    NotOwned,
    /// The building is not the upgrade's `BuildingID`.
    WrongBuilding,
    /// The building has no life left.
    Dead,
    /// A cost the building's race's side bank does not hold.
    MissingGoods,
}

/// The upgrade ids that summon a titan when they finish (0x006d8c50's first case group).
pub fn is_titan(upgrade: u16) -> bool {
    matches!(upgrade, 1 | 7 | 13 | 19 | 25 | 31)
}

/// The upgrade ids of the swarm summons (0x25..=0x2a), consumed by their summon.
pub fn is_swarm(upgrade: u16) -> bool {
    matches!(upgrade, 37..=42)
}

/// The upgrade ids of the building-destructor plans (0x31..=0x36), consumed by their summon.
pub fn is_siege(upgrade: u16) -> bool {
    matches!(upgrade, 49..=54)
}

/// The upgrade ids of the titan advancements (0x2b..=0x30).
pub fn is_titan_upgrade(upgrade: u16) -> bool {
    matches!(upgrade, 43..=48)
}

/// The units an advancement replaces when they are ordered (RTS-01-37 r46, 0x006fa4a3 called
/// from the order 0x006bb290): `(unit, upgrade that must be learned, the unit trained instead)`.
/// The replacement is a unit row of its own, so its equipment (chunk 2025: the shield, a better
/// weapon, armour) and its attributes are the upgraded unit's.
pub const UNIT_UPGRADES: [(u16, u16, u16); 36] = [
    (0x21a, 6, 0x4cb),
    (0x21b, 4, 0x4c9),
    (0x21c, 2, 0x4c7),
    (0x21d, 3, 0x4c8),
    (0x21e, 5, 0x4ca),
    (0x221, 8, 0x4cd),
    (0x222, 10, 0x4d8),
    (0x223, 10, 0x4d7),
    (0x224, 10, 0x59b),
    (0x225, 0xc, 0x4cf),
    (0x227, 0xb, 0x4ce),
    (0x228, 9, 0x4d0),
    (0x229, 0x14, 0x4e1),
    (0x22b, 0x16, 0x4de),
    (0x22c, 0x15, 0x4df),
    (0x22e, 0x17, 0x4dd),
    (0x22f, 0x18, 0x4e0),
    (0x230, 0x14, 0x4e2),
    (0x231, 0x20, 0x50e),
    (0x232, 0x21, 0x511),
    (0x234, 0x23, 0x510),
    (0x235, 0x23, 0x513),
    (0x236, 0x22, 0x50f),
    (0x238, 0x24, 0x512),
    (0x239, 0xe, 0x4d2),
    (0x23a, 0xf, 0x4d6),
    (0x23c, 0x10, 0x4d3),
    (0x23d, 0x10, 0x4d4),
    (0x23f, 0x11, 0x4d5),
    (0x241, 0x1e, 0x507),
    (0x242, 0x1d, 0x50a),
    (0x243, 0x1d, 0x509),
    (0x244, 0x1c, 0x506),
    (0x245, 0x1e, 0x508),
    (0x247, 0x1a, 0x504),
    (0x248, 0x1b, 0x505),
];

/// The upgrade that repairs a dwarf building for a third of its damage (0x006d6d80 with 0x12).
pub const DWARF_THIRD_UPGRADE: u16 = 18;

/// The dwarves' third (0x006D6D80's gate on upgrade 0x12): the blow becomes
/// `(damage * 100 / 3 + 50) / 100`, applied before the siege multiplier.
pub fn dwarf_third(damage: u16) -> u16 {
    (((u32::from(damage) * 100) / 3 + 50) / 100) as u16
}

/// The repair amount of one payment (0x006e4020: every fourth builder stroke on a damaged
/// building): the worker's level row's `HealthFactor` (chunk 2048, 0x0066f0b0), times two,
/// plus fifty, over one hundred.
pub fn repair_amount(health_factor: u16) -> u16 {
    ((u32::from(health_factor) * 2 + 50) / 100).min(u32::from(u16::MAX)) as u16
}

/// The repair cost of one payment by the building's race (0x006def20): races 1 and 4 pay one
/// wood and one stone, races 2 and 6 two stone, races 3 and 5 two wood.
pub fn repair_cost(race: u8) -> &'static [(u8, u16)] {
    use crate::rts::goods::good;
    match race {
        1 | 4 => &[(good::WOOD, 1), (good::STONE, 1)],
        2 | 6 => &[(good::STONE, 2)],
        3 | 5 => &[(good::WOOD, 2)],
        _ => &[],
    }
}

/// The blocks a summon's scale touches, all with their base value (0x006F6DC9, 0x006F6781,
/// 0x006F7599). The four resistances and the three speeds keep the creature row's values.
const SCALED: [AttributeId; 10] = [
    AttributeId::Armor,
    AttributeId::Life,
    AttributeId::Mana,
    AttributeId::Agility,
    AttributeId::Charisma,
    AttributeId::Dexterity,
    AttributeId::Intelligence,
    AttributeId::Stamina,
    AttributeId::Strength,
    AttributeId::Wisdom,
];

/// Whether the scale's extra term from level 31 on goes to this block: the seven attributes have
/// it, armour, life and mana do not.
fn takes_the_extra_term(id: AttributeId) -> bool {
    !matches!(
        id,
        AttributeId::Armor | AttributeId::Life | AttributeId::Mana
    )
}

/// One base of a summon (0x006F6DC9, 0x006F6781, 0x006F7599): times
/// `(level * factor + 5000) / 10000`.
fn summon_scaled(base: u16, level: u8, factor: u16) -> u32 {
    u32::from(base) * (u32::from(level) * u32::from(factor) + 5000) / 10000
}

/// What the seven attributes gain on top from level 31 on: `4 * level - 120` for a titan, else
/// `2 * level - 60`.
fn summon_extra(level: u8, titan: bool) -> u32 {
    let above = u32::from(level.saturating_sub(30));
    match titan {
        true => above * 4,
        false => above * 2,
    }
}

/// The level a swarm animal or a destructor keeps once its values are set: from 31 on 60 % of the
/// player's figure's (0x006F6781, 0x006F7599); a titan's stays (0x006F6DC9).
fn kept_level(level: u8, titan: bool) -> u8 {
    if titan || level < 31 {
        return level;
    }
    u8::try_from(u32::from(level) * 10 * 60 / 1000).unwrap_or(level)
}

/// Scale a figure that stands at the level it was summoned with. Life and mana were derived from
/// the unscaled stamina and wisdom and are scaled like the rest; they are not derived again.
fn scale_summon(figure: &mut Figure, factor: u16, titan: bool) {
    let level = figure.level;
    for id in SCALED {
        let block = figure.stats.get_mut(id);
        let mut value = summon_scaled(block.base, level, factor);
        if takes_the_extra_term(id) {
            value += summon_extra(level, titan);
        }
        block.base = u16::try_from(value).unwrap_or(u16::MAX);
    }
    figure.level = kept_level(level, titan);
}

impl crate::world::World {
    /// The unit a player's order trains once the advancements are counted (0x006fa4a3): the
    /// replacement of [`UNIT_UPGRADES`] when its upgrade is learned, else the unit itself.
    /// Shipped ids are mapped through the faction tables, so a mod race follows the same rule.
    pub fn upgraded_unit(&self, player: u16, race: u8, unit: u16) -> u16 {
        let engine = self.engine_unit(unit);
        for &(from, upgrade, to) in &UNIT_UPGRADES {
            if from == engine {
                if self.has_upgrade(player, self.faction_upgrade(race, upgrade)) {
                    return self.faction_unit(race, to);
                }
                break;
            }
        }
        unit
    }

    /// Whether the player's list holds the id with flag 1 (0x006a51a0).
    pub fn has_upgrade(&self, player: u16, upgrade: u16) -> bool {
        self.rts
            .upgrades
            .get(&player)
            .and_then(|l| l.get(&upgrade))
            .copied()
            == Some(LEARNED)
    }

    /// Whether the player's list holds the id at all, pending or learned (0x006a5120).
    pub fn holds_upgrade(&self, player: u16, upgrade: u16) -> bool {
        self.rts
            .upgrades
            .get(&player)
            .is_some_and(|l| l.contains_key(&upgrade))
    }

    /// The owner's live swarm units of a race (the engine's player byte `+0x187 + race`,
    /// 0x006a2890, kept by the death cleanup): the figures of one of the race's swarm
    /// creatures (0x006b3560).
    pub fn live_swarm(&self, player: u16, race: u8) -> u8 {
        let engine = self.engine_race(race);
        let creatures: Vec<u16> = SWARM_CREATURES
            .iter()
            .filter(|(r, _)| *r == engine)
            .map(|&(_, c)| c)
            .collect();
        self.figures()
            .filter(|(_, f)| {
                f.owner == player
                    && !f.has_flag(figure_flags::DEAD)
                    && creatures.contains(&self.engine_unit(f.unit_id))
            })
            .count()
            .min(u8::MAX as usize) as u8
    }

    /// A live titan of the race the player owns (0x00700ba6: a live figure whose unit is one
    /// of 0x006b3590's titan ids of that race).
    fn live_titan(&self, player: u16, race: u8) -> bool {
        let engine = self.engine_race(race);
        let titans: Vec<u16> = TITAN_CREATURES
            .iter()
            .filter(|(r, _, _)| *r == engine)
            .flat_map(|&(_, base, upgraded)| [base, upgraded])
            .collect();
        self.figures().any(|(_, f)| {
            f.owner == player
                && !f.has_flag(figure_flags::DEAD)
                && f.race == race
                && titans.contains(&self.engine_unit(f.unit_id))
        })
    }

    /// Command `0xFA6`: buy the upgrade at the building (0x00726f40, validator 0x00726980).
    pub fn activate_upgrade(
        &mut self,
        player: u16,
        building: u16,
        upgrade: u16,
    ) -> Result<(), UpgradeError> {
        let Some(def) = self
            .rts
            .catalog
            .as_ref()
            .and_then(|c| c.upgrades.get(&upgrade).cloned())
        else {
            return Err(UpgradeError::Unknown);
        };
        let Some(rec) = self.rts.records.get(&building) else {
            return Err(UpgradeError::NotOwned);
        };
        if rec.owner != player {
            return Err(UpgradeError::NotOwned);
        }
        if rec.kind != def.building {
            return Err(UpgradeError::WrongBuilding);
        }
        if rec.health == 0 {
            return Err(UpgradeError::Dead);
        }
        if self.holds_upgrade(player, upgrade) {
            return Err(UpgradeError::Held);
        }
        let race = rec.race;
        let side = crate::rts::goods::side_of_race(race);
        let affordable = self
            .rts
            .stocks
            .players
            .get(&player)
            .is_some_and(|s| s.affords(side, &def.cost));
        if !affordable {
            return Err(UpgradeError::MissingGoods);
        }
        // Pay, list pending, and start the countdown with the stored summon count.
        if let Some(s) = self.rts.stocks.players.get_mut(&player) {
            s.spend(side, &def.cost);
        }
        self.rts
            .upgrades
            .entry(player)
            .or_default()
            .insert(upgrade, PENDING);
        let summons = 10 - self.live_swarm(player, race);
        self.rts.upgrading.insert(
            building,
            BuildingUpgrade {
                upgrade,
                ticks: def.ticks(),
                summons,
            },
        );
        // The destructor plans show the building as working while they run (0x006d6f50).
        if is_siege(self.engine_upgrade(upgrade)) {
            if let Some(rec) = self.rts.records.get_mut(&building) {
                rec.flags |= crate::rts::construction::building_flags::WORKING;
            }
        }
        Ok(())
    }

    /// The upgrade countdown (0x006daef0's second map): every tick each running upgrade loses
    /// one tick; at none left it completes (0x006d8c50) and is removed from the building.
    /// 0x006daef0 tests the stored count before subtracting it: a count below 2 completes, else
    /// it is decremented. A count written as `T = ProductionTime * 10 / 1000` (0x006d6f50)
    /// therefore finishes on the T-th pass, i.e. once this decrement reaches 0.
    pub(crate) fn upgrades_pass(&mut self) {
        for u in self.rts.upgrading.values_mut() {
            u.ticks = u.ticks.saturating_sub(1);
        }
        let done: Vec<u16> = self
            .rts
            .upgrading
            .iter()
            .filter(|(_, u)| u.ticks == 0)
            .map(|(b, _)| *b)
            .collect();
        for building in done {
            let Some(u) = self.rts.upgrading.remove(&building) else {
                continue;
            };
            self.complete_upgrade(building, u);
        }
    }

    /// A finished upgrade (0x006d8c50): the id is learned, and by family the summon spawns or
    /// the one-shot ids are consumed.
    fn complete_upgrade(&mut self, building: u16, u: BuildingUpgrade) {
        let Some(rec) = self.rts.records.get(&building) else {
            return;
        };
        let (player, race, cell) = (rec.owner, rec.race, rec.cell);
        if let Some(list) = self.rts.upgrades.get_mut(&player) {
            list.insert(u.upgrade, LEARNED);
        }
        // The tool box posts event 0x2F after every completed entry (0x006DAEF0, RTS-01-71).
        self.rts.events.push(crate::rts::RtsEvent::UpgradeDone {
            player,
            building,
            upgrade: u.upgrade,
        });
        // The engine's families switch on the shipped upgrade ids; a faction's copied upgrade
        // reads its engine upgrade (chunk 2035, FACTION-01).
        let engine = self.engine_upgrade(u.upgrade);
        let engine_race = self.engine_race(race);
        if is_titan(engine) {
            // One titan of the race: the stronger creature once its advancement is held
            // (0x006f6dc9 tests 0x006a5120, pending or learned).
            let Some((_, base, upgraded)) = TITAN_CREATURES
                .iter()
                .find(|(r, _, _)| *r == engine_race)
                .copied()
            else {
                return;
            };
            // The faction's own copy of each creature (chunk 2034), so the titan wears its
            // faction's unit row and its army-count family (0x006B34D0).
            let better = self.holds_upgrade(
                player,
                self.faction_upgrade(race, race_titan_upgrade_of(engine_race)),
            );
            // Only the stronger creature takes the larger factor (0x006F6DC9).
            let (unit, factor) = if better {
                (upgraded, UPGRADED_TITAN_LEVEL_FACTOR)
            } else {
                (base, SUMMON_LEVEL_FACTOR)
            };
            let unit = self.faction_unit(race, unit);
            self.spawn_summon(player, race, unit, cell, factor);
        } else if is_titan_upgrade(engine) {
            // The advancement only stays bought while a titan of the race lives (0x00700ba6);
            // without one the titan itself is revoked (0x006a5080 with the race's titan id).
            if !self.live_titan(player, race) {
                if let Some((titan, _)) = race_titan_ids_of(engine_race) {
                    let titan = self.faction_upgrade(race, titan);
                    if let Some(list) = self.rts.upgrades.get_mut(&player) {
                        list.remove(&titan);
                    }
                }
            }
        } else if is_swarm(engine) || is_siege(engine) {
            let creatures = if is_swarm(engine) {
                SWARM_CREATURES
            } else {
                SIEGE_CREATURES
            };
            if let Some(&(_, unit)) = creatures.iter().find(|(r, _)| *r == engine_race) {
                let unit = self.faction_unit(race, unit);
                let count = if is_swarm(engine) {
                    usize::from(u.summons)
                } else {
                    1
                };
                for _ in 0..count {
                    self.spawn_summon(player, race, unit, cell, SUMMON_LEVEL_FACTOR);
                }
            }
            // Both families are one-shot: the id comes off the list again (0x006daef0's
            // 0x006a5080 after the completion).
            if let Some(list) = self.rts.upgrades.get_mut(&player) {
                list.remove(&u.upgrade);
            }
            if let Some(rec) = self.rts.records.get_mut(&building) {
                rec.flags &= !crate::rts::construction::building_flags::WORKING;
            }
        }
    }

    /// The summoned figure of `unit` at the first free standing place around `cell`, owned by
    /// `player` (0x006f6781's spawn): rings 0..=20 in the building's sector, before a slot or unit
    /// row is taken. The unit row's figure where chunk 2024 has one, else the creature's, both at
    /// the level of the player's figure ([`World::summon_level`]); then the unit's armour takes that
    /// level's share, as the place step 0x00700C45 gives it, and [`scale_summon`] sets the values.
    fn spawn_summon(&mut self, player: u16, race: u8, unit: u16, cell: Cell, factor: u16) {
        // The building's own cell lies inside its footprint: a big headquarters' anchor may carry
        // no sector there, and the search would then only accept other sector-less cells. The
        // engine passes the building's sector, so take it from the ground when the anchor has
        // none (any walk sector, 0x0074E9A0's -1).
        let sector = self.grid.sector(cell);
        let cell = self
            .free_standing_place(cell, 0, SUMMON_RINGS, sector)
            // Ours: a building's anchor may lie at a sector border (a big headquarters' own
            // sector then holds nothing but its footprint), and the engine's search takes the
            // `-1` any-walk-sector argument for exactly that case (0x0074E9A0).
            .or_else(|| {
                self.free_standing_place(cell, 0, SUMMON_RINGS, crate::spawn::ANY_WALK_SECTOR)
            });
        let Some(cell) = cell else {
            return;
        };
        let Some(slot) = self.free_slot() else {
            return;
        };
        let level = self
            .summon_level(player)
            .unwrap_or_else(|| self.creature_level(unit));
        let mut figure = self
            .units
            .as_ref()
            .and_then(|units| units.build_figure_at_level(unit, level, cell, player, 0))
            .unwrap_or_else(|| self.creature_fallback(unit, level, player, race, cell));
        figure.unit_id = unit;
        figure.race = race;
        let titan = is_titan_family(self.engine_unit(unit));
        if let Some(units) = &self.units {
            // `build_figure_at_level` already gave the row's armour the level's share with the
            // creature row's race; set the base from the row it read, not a multiple of what
            // the figure holds, so it cannot be scaled twice. The player's race counts through
            // `engine_race`: a faction takes the share of the race it copies, and a creature
            // fallback without a unit row (no row, `None`) keeps the value it has.
            if let Some(base) = units.placed_armor_base(unit, level, self.engine_race(race)) {
                figure.stats.armor.base = base;
            }
        }
        scale_summon(&mut figure, factor, titan);
        // The shared place step 0x00700C45 stamps the created figure's kind through 0x006B7110:
        // 11, or 17 for a merchant unit (RTS-01-108). `build_figure` already carries it
        // (FIG-STAT-T5); a creature fallback has no unit row and stands as an ordinary unit. The
        // kind must survive the job reset below: it is what makes a siege destructor a warrior
        // and lets the side's army word take three for it (0x005C1510, 0x006B34D0).
        let kind = if figure.job.task == 0 {
            crate::figure::KIND_UNIT
        } else {
            figure.job.task
        };
        figure.job = JobRecord {
            id: JobId::NOTHING,
            task: kind,
            flags: job_flags::RUN_MODE,
            ..JobRecord::default()
        };
        self.insert(slot, figure);
        self.start_idle(slot);
    }

    /// The level a player's upgrade summons are made at: that of the player's figure (0x006793D0
    /// gives the slot, 0x006792B0 its level). The engine clears that slot when the avatar's death
    /// job runs (0x006E8680) and has none for a player without an avatar. `None` then: what the
    /// engine reads from its empty record 0 is not settled (RTS-01-37), so the caller keeps the
    /// creature row's own level.
    fn summon_level(&self, player: u16) -> Option<u8> {
        self.avatar_of(player)
            .and_then(|i| self.figure(i))
            .filter(|f| !f.has_flag(figure_flags::DEAD))
            .map(|f| f.level)
    }

    /// The level of `unit`'s creature row, at least 1.
    fn creature_level(&self, unit: u16) -> u8 {
        let of_unit = self.units.as_ref().and_then(|units| units.unit(unit));
        let of_creature = || {
            let catalog = self.rts.catalog.as_ref()?;
            catalog.creatures.get(&unit).map(|(level, _)| *level)
        };
        of_unit
            .map(|def| def.level)
            .or_else(of_creature)
            .unwrap_or(1)
            .max(1)
    }

    /// A figure from the creature row of `creo` when the unit table has none.
    fn creature_fallback(&self, creo: u16, level: u8, player: u16, race: u8, cell: Cell) -> Figure {
        let mut f = Figure {
            race,
            level,
            owner: player,
            ..Figure::default()
        };
        if let Some(bases) = self
            .rts
            .catalog
            .as_ref()
            .and_then(|c| c.creature_bases.get(&creo).copied())
        {
            for id in crate::stats::AttributeId::ALL {
                if let Some(&v) = bases.get(id as usize) {
                    f.stats.get_mut(id).base = v;
                }
            }
        }
        if let Some(units) = &self.units {
            units.derive_life_mana(&mut f, false);
        }
        f.cell = cell;
        f.destination = cell;
        f
    }
}

/// The race's titan upgrade id (the second of 0x00726800's pairs).
fn race_titan_upgrade_of(race: u8) -> u16 {
    race_titan_ids_of(race).map_or(0, |(_, upgrade)| upgrade)
}

/// The race's `(titan, titan upgrade)` ids.
fn race_titan_ids_of(race: u8) -> Option<(u16, u16)> {
    crate::rts::catalog::race_titan_ids(race)
}

impl crate::world::World {
    /// The death cleanup's titan rule (0x006FF4DA -> 0x00726800): when the dead figure is a
    /// titan (0x006b3590) and its owner holds both the race's titan advancement and the
    /// race's titan, the titan's id comes off the list — the manual's "when a Titan is killed
    /// you may no longer evoke him"; the engine only takes it while the advancement is held.
    pub fn titan_fell(&mut self, dead: u16) {
        let Some(f) = self.figure(dead) else {
            return;
        };
        // The family is an engine unit id; a faction's titan names its engine unit (2034).
        if !is_titan_family(self.engine_unit(f.unit_id)) {
            return;
        }
        let (owner, race) = (f.owner, f.race);
        let Some((titan, upgrade)) = race_titan_ids_of(self.engine_race(race)) else {
            return;
        };
        let (titan, upgrade) = (
            self.faction_upgrade(race, titan),
            self.faction_upgrade(race, upgrade),
        );
        if self.holds_upgrade(owner, upgrade) && self.holds_upgrade(owner, titan) {
            if let Some(list) = self.rts.upgrades.get_mut(&owner) {
                list.remove(&titan);
            }
        }
    }
}

/// Whether a unit id is one of the titan ids (0x006b3590), whose scale branch differs: 0x417,
/// 0x437, 0x44A..=0x44D and 0x8E9..=0x8EE - twelve units. **0x449 is not one**: the compare is
/// `0x449 < id`, and unit 1097 (0x449) is the unique ghost Shin Tar Guar, a paladin body with
/// `Scaling` 130 (FIG-STAT-T9 rule 4, correcting RTS-01-37).
fn is_titan_family(unit: u16) -> bool {
    matches!(unit, 0x417 | 0x437 | 0x44A..=0x44D | 0x8E9..=0x8EE)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::expect_used)]

    use super::*;
    use crate::rts::goods::{good, Stock};

    #[test]
    fn the_repair_costs_follow_the_race() {
        assert_eq!(repair_cost(1), &[(good::WOOD, 1), (good::STONE, 1)]);
        assert_eq!(repair_cost(4), &[(good::WOOD, 1), (good::STONE, 1)]);
        assert_eq!(repair_cost(2), &[(good::STONE, 2)]);
        assert_eq!(repair_cost(6), &[(good::STONE, 2)]);
        assert_eq!(repair_cost(3), &[(good::WOOD, 2)]);
        assert_eq!(repair_cost(5), &[(good::WOOD, 2)]);
    }

    /// FIG-STAT-T9 rule 4 (0x006B3590): twelve unit ids are titans - 0x417, 0x437, 0x44A..=0x44D
    /// and 0x8E9..=0x8EE. **0x449 is not one** (the compare is `0x449 < id`): unit 1097 is the
    /// unique ghost Shin Tar Guar, a paladin body with `Scaling` 130, and must not count as a
    /// titan for `titan_fell` or the level-31 correction (FIG-STAT-T9, correcting RTS-01-37).
    #[test]
    fn the_titan_family_is_the_engines_twelve_ids() {
        for id in [
            0x417u16, 0x437, 0x44A, 0x44B, 0x44C, 0x44D, 0x8E9, 0x8EA, 0x8EB, 0x8EC, 0x8ED, 0x8EE,
        ] {
            assert!(is_titan_family(id), "unit {id:04X} is a titan");
        }
        for id in [0x418u16, 0x449, 0x44E, 0x8E8, 0x8EF] {
            assert!(!is_titan_family(id), "unit {id:04X} is no titan");
        }
    }

    /// RTS-01-37 (0x006F6DC9, 0x006F6781): integer division throughout, the extra term from level
    /// 31 on for the seven attributes only, the level cut to 60 % for all but titans.
    #[test]
    fn a_summon_is_scaled_by_the_player_figures_level() {
        assert_eq!(summon_scaled(250, 25, SUMMON_LEVEL_FACTOR), 228);
        assert_eq!(summon_scaled(250, 25, UPGRADED_TITAN_LEVEL_FACTOR), 239);
        assert_eq!(summon_scaled(250, 0, SUMMON_LEVEL_FACTOR), 125);
        assert_eq!((summon_extra(30, true), summon_extra(31, true)), (0, 4));
        assert_eq!((summon_extra(30, false), summon_extra(35, false)), (0, 10));
        assert_eq!((kept_level(30, false), kept_level(31, false)), (30, 18));
        assert_eq!((kept_level(50, false), kept_level(50, true)), (30, 50));
    }

    #[test]
    fn resistances_and_speeds_keep_their_values() {
        let mut f = Figure {
            level: 40,
            ..Figure::default()
        };
        for id in AttributeId::ALL {
            f.stats.get_mut(id).base = 100;
        }
        scale_summon(&mut f, SUMMON_LEVEL_FACTOR, false);
        // 100 * (40 * 166 + 5000) / 10000 = 116, and 20 more on the seven attributes.
        for id in AttributeId::ALL {
            let want = match id {
                AttributeId::Armor | AttributeId::Life | AttributeId::Mana => 116,
                _ if SCALED.contains(&id) => 136,
                _ => 100,
            };
            assert_eq!(f.stats.get(id).base, want, "{id:?}");
        }
        assert_eq!(f.level, 24);
    }

    #[test]
    fn the_repair_amount_scales_with_the_level_row() {
        // Level 1 (HealthFactor 100): (100 * 2 + 50) / 100 = 2.
        assert_eq!(repair_amount(100), 2);
        // Level 30 (1390): (1390 * 2 + 50) / 100 = 28.
        assert_eq!(repair_amount(1390), 28);
    }

    #[test]
    fn the_upgrade_families_are_disjoint() {
        // The summoning families cover their ids exactly; the rest of chunk 2036 (the
        // per-race building advancements like 18, the dwarves' third) carry no family arm.
        for id in 1..=54u16 {
            let families = [
                is_titan(id),
                is_swarm(id),
                is_siege(id),
                is_titan_upgrade(id),
            ]
            .into_iter()
            .filter(|&b| b)
            .count();
            assert!(families <= 1, "upgrade {id} sits in more than one family");
        }
        assert!(is_titan(1) && is_titan(31));
        assert!(is_swarm(37) && is_swarm(42));
        assert!(is_siege(49) && is_siege(54));
        assert!(is_titan_upgrade(43) && is_titan_upgrade(48));
        assert!(!is_titan(18) && !is_swarm(18) && !is_siege(18) && !is_titan_upgrade(18));
    }

    /// FACTION-01: a faction buys its own copy of a titan upgrade (chunk 2035 row 55 -> the
    /// engine's 1) at its own copy of the large headquarters and gets its own copy of the titan
    /// creature (chunk 2034: unit 11 -> 1099), the family read through the engine ids.
    #[test]
    fn a_copied_faction_buys_its_titan() {
        use crate::rts::catalog::{BuildingDef, RaceDef, RtsCatalog, UpgradeDef};
        let mut catalog = RtsCatalog::default();
        catalog.race_defs.extend(
            crate::rts::catalog::DEFAULT_RACE_DEFS
                .iter()
                .copied()
                .map(|d| (d.race, d)),
        );
        catalog.race_defs.insert(
            7,
            RaceDef {
                race: 7,
                headquarters: (50, 51, 54),
                monument: 0x400,
                rune_race: 7,
                engine_race: 1,
            },
        );
        for id in [50u8, 51, 54] {
            catalog.buildings.insert(
                id,
                BuildingDef {
                    id,
                    race: 7,
                    ..BuildingDef::default()
                },
            );
        }
        catalog.upgrades.insert(
            55,
            UpgradeDef {
                id: 55,
                building: 54,
                cost: vec![(good::IRON, 500), (good::ARIA, 300)],
                time_ms: 100,
                ..UpgradeDef::default()
            },
        );
        catalog.upgrade_engine.insert(55, 1);
        catalog.unit_engine.insert(11, 1099);
        catalog.unit_race.insert(11, 7);
        let mut world = crate::world::World::new(
            crate::map::MapGrid::flat(64),
            crate::job::JobTable::from_millis(&[]),
        );
        world.rts.catalog = Some(std::sync::Arc::new(catalog));
        let kind = world
            .place_building(1, 54, crate::figure::Cell::new(20, 20), 0, &[])
            .expect("the large headquarters stands");
        world.complete_building(kind);
        // A mod race pays from the dark bank (goods::side_of_race, RACE-NEW).
        let side = crate::rts::goods::side_of_race(7);
        for (g, n) in [(good::IRON, 1000), (good::ARIA, 1000)] {
            world.rts.stocks.get_mut(1).add(side, g, n);
        }
        world.activate_upgrade(1, kind, 55).expect("bought");
        let mut planner = crate::GridPlanner;
        for _ in 0..40 {
            world.step(&mut planner);
        }
        assert!(world.rts.upgrading.is_empty(), "the upgrade completed");
        assert!(world.holds_upgrade(1, 55));
        let titan = world
            .figures()
            .find(|(_, f)| f.owner == 1 && f.unit_id == 11)
            .map(|(i, _)| i);
        assert!(
            titan.is_some(),
            "the copy's titan stands: {:?}",
            world
                .figures()
                .map(|(i, f)| (i, f.unit_id, f.race))
                .collect::<Vec<_>>()
        );
        // The summon keeps the engine unit's family (0x006B3590): the copy's titan reads as one.
        let titan_unit = world.figure(titan.unwrap()).unwrap().unit_id;
        assert_eq!(world.engine_unit(titan_unit), 1099);
        assert_eq!(world.figure(titan.unwrap()).unwrap().race, 7);
    }

    #[test]
    fn a_stock_check_of_the_titan_cost() {
        // The human titan (chunk 2036 id 1): 500 iron and 300 aria.
        let mut s = Stock::default();
        s.add(0, good::IRON, 500);
        assert!(!s.affords(0, &[(good::IRON, 500), (good::ARIA, 300)]));
        s.add(0, good::ARIA, 300);
        assert!(s.affords(0, &[(good::IRON, 500), (good::ARIA, 300)]));
    }
}

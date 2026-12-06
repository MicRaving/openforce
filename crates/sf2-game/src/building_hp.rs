// SPDX-License-Identifier: GPL-3.0-or-later
//! Building hit points, armour, the damage a building takes and its destruction
//! (`SF2-RULES-G-BUILDINGHP`, `-BUILDINGHIT`, `-BUILDINGDEATH`).
//!
//! A building keeps no [`crate::FigureStats`]: its maximum health and armour are its database
//! row's numbers times its level, and the world keeps only what a building has lost
//! (`src: 0x008204B0 [decomp]`). The receive routine is the building's own
//! (`src: 0x008222A0 [decomp]`): the attacker's hooks run, the entries of damage types 2 and 7 are
//! zeroed, the sum leaves the health, and a building at no health is destroyed
//! (`src: 0x00824BB0 [decomp]`). There is no hit roll, no hit reaction and no difficulty factor.

use std::collections::BTreeMap;

use sf2_data::ai::ClanParameter;
use sf2_data::layers::LayerStack;
use sf2_data::tables::{BuildingRts, BuildingShare};

use crate::combat::{roll_damage, AttackEntry, DamageRange, PHYSICAL};
use crate::stats::{FigureClass, FigureStats};
use crate::world::{EntityClass, EntityId, World};

/// The damage types a building ignores (`src: 0x008222A0 [decomp]`: entries of type 7 and 2 are
/// set to nothing before the sum).
pub const IGNORED_TYPES: [u8; 2] = [2, 7];
/// The damage `BuildingDestroy` applies (`src: 0x008650F0 [decomp]`: `0x0080AC80(3, 320000.0)`).
pub const DESTROY_DAMAGE: (u8, f32) = (3, 320_000.0);
/// The maximum health of a building under construction before any work is done in it
/// (`src: 0x008224D0 [decomp]`: the constructor of an unfinished building sets 0.1).
pub const UNBUILT_HEALTH: f32 = 0.1;
/// The share of the construction cost an unfinished building gives back, before the work done is
/// taken off (`src: 0x00824BB0 [decomp]`: `amount x 0x5A / 100`).
pub const REFUND_PERCENT: u32 = 90;

/// One upgrade's bonus to the building that holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpgradeBonus {
    /// The upgrade id.
    pub id: u16,
    /// Health added (the upgrade entry's first word after its id, `src: 0x00724CE0 [decomp]`).
    pub health: u16,
    /// Armour added (the next word, `src: 0x00724CC0 [decomp]`).
    pub armour: u16,
}

/// What a database row gives a building.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildingRow {
    /// Health at level 1 (`src: 0x00725C30 [decomp]`).
    pub health: u16,
    /// Armour at level 1 (the row's next word, `src: 0x00725C20 [decomp]`).
    pub armour: u16,
    /// The upgrades' bonuses.
    pub upgrades: Vec<UpgradeBonus>,
}

/// The building rows and the map's level words: rebuilt by every load, never saved.
#[derive(Debug, Clone, Default)]
pub struct BuildingRows {
    /// By `(rts, id)`: chunk 9008 when `rts`, chunk 9007 otherwise.
    rows: BTreeMap<(bool, u16), BuildingRow>,
    /// The level word of the map's building records, by entity number.
    words: BTreeMap<u32, u16>,
}

impl BuildingRows {
    /// Read chunks 9007 and 9008 from the stack, keeping the map's level words.
    pub(crate) fn load(&mut self, stack: &LayerStack) {
        for chunk in [9007u16, 9008] {
            for resolved in stack.iter_chunk(chunk) {
                let Some(share) = BuildingShare::of(resolved.record) else {
                    continue;
                };
                let Some(id) = share.id() else { continue };
                let upgrades = BuildingRts::of(resolved.record).map_or_else(Vec::new, |rts| {
                    rts.upgrades()
                        .iter()
                        .filter_map(|u| {
                            Some(UpgradeBonus {
                                id: u.upgrade_id()?,
                                health: u.unknown_0x03().unwrap_or(0),
                                armour: u.unknown_0x05().unwrap_or(0),
                            })
                        })
                        .collect()
                });
                self.rows.insert(
                    (chunk == 9008, id),
                    BuildingRow {
                        health: share.health_max().unwrap_or(0),
                        armour: share.unknown_0x06().unwrap_or(0),
                        upgrades,
                    },
                );
            }
        }
    }

    pub(crate) fn set_word(&mut self, id: EntityId, word: u16) {
        self.words.insert(id.0, word);
    }
}

/// What a damaged building keeps: the level its numbers were taken at and the health it lost.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wound {
    /// The level at the first blow.
    pub level: u16,
    /// Health lost.
    pub damage: f32,
}

/// What happened to buildings, for a test or a front end.
#[derive(Debug, Clone, PartialEq)]
pub enum BuildingEvent {
    /// A building was destroyed.
    Destroyed {
        /// The tick.
        tick: u64,
        /// The building.
        building: EntityId,
        /// Who dealt the last blow, if anybody.
        by: Option<EntityId>,
        /// The goods an unfinished building gave its owner back.
        refund: Vec<(u8, u16)>,
    },
}

/// The saved state of the buildings' health.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BuildingState {
    pub(crate) wounds: BTreeMap<u32, Wound>,
    pub(crate) events: Vec<BuildingEvent>,
}

impl BuildingState {
    /// The state as words for [`World::state_hash`].
    pub(crate) fn words(&self) -> Vec<u64> {
        let mut out = Vec::new();
        for (id, wound) in &self.wounds {
            out.extend([
                u64::from(*id),
                u64::from(wound.level),
                u64::from(wound.damage.to_bits()),
            ]);
        }
        out
    }
}

/// The building's level from its owner's level word: `max(level, 1)`
/// (`src: 0x008204B0 [decomp]`).
fn at_least_one(level: u16) -> u16 {
    level.max(1)
}

/// What an unfinished building gives back for one cost entry: `(100 - done%) x (amount x 90 /
/// 100) / 100`, cut to a byte (`src: 0x00824BB0`, `0x0083C470 [decomp]`).
#[must_use]
pub fn refund_amount(amount: u16, done_percent: u32) -> u16 {
    let kept = u32::from(amount) * REFUND_PERCENT / 100;
    let back = 100u32.saturating_sub(done_percent.min(100)) * kept / 100;
    u16::try_from(back & 0xFF).unwrap_or(0)
}

impl World {
    /// Give the world a building row (a world loaded without a layer stack has none).
    pub fn set_building_row(&mut self, rts: bool, id: u16, row: BuildingRow) {
        std::sync::Arc::make_mut(&mut self.building_rows)
            .rows
            .insert((rts, id), row);
    }

    /// Everything destroyed since the last call, oldest first.
    pub fn take_building_events(&mut self) -> Vec<BuildingEvent> {
        std::mem::take(&mut self.building_hp.events)
    }

    fn building_row(&self, id: EntityId) -> Option<&BuildingRow> {
        let e = self.entity(id)?;
        if e.class != EntityClass::Building {
            return None;
        }
        let kind = u16::try_from(e.kind).ok()?;
        self.building_rows.rows.get(&(e.rts, kind))
    }

    /// The level a building's numbers are taken at (`src: 0x008204B0 [decomp]`): an owned RTS
    /// building takes its owner's level - a computer player's clan parameter 4, a person's
    /// `(avatar level + 1) x 3 / 5` (`src: 0x00A3B0F0`, `0x007DD360 [decomp]`) - and every
    /// other building the level word of its map record. At least 1. The engine writes it when the
    /// building is made; the port fixes it at the building's first blow.
    #[must_use]
    pub fn building_level(&self, id: EntityId) -> u16 {
        if let Some(wound) = self.building_hp.wounds.get(&id.0) {
            return wound.level;
        }
        let Some(e) = self.entity(id) else {
            return 1;
        };
        match e.owner.as_deref() {
            Some(owner) if e.rts => at_least_one(self.player_rts_level(owner)),
            _ => at_least_one(self.building_rows.words.get(&id.0).copied().unwrap_or(1)),
        }
    }

    /// A player's level as its buildings read it (`SF2-RULES-G-BUILDINGHP`).
    fn player_rts_level(&self, player: &str) -> u16 {
        if let Some(level) = self.match_level(player) {
            return level;
        }
        if self.human_players().contains(&player) {
            let avatar = self.avatar_xp(player).map_or(1, |xp| xp.level);
            return u16::try_from((u32::from(avatar) + 1) * 3 / 5).unwrap_or(u16::MAX);
        }
        let level = self.clan_state(player).map_or_else(
            || ClanParameter::Level.default_value(),
            |clan| clan.params.parameter(ClanParameter::Level),
        );
        u16::try_from(level).unwrap_or(u16::MAX)
    }

    /// The bonus sum of the finished upgrades of a building (`src: 0x008204B0 [decomp]` walks the
    /// upgrade aspect's finished entries).
    fn upgrade_bonus(&self, id: EntityId, row: &BuildingRow) -> (u32, u32) {
        let done = self.upgrades_done(id);
        row.upgrades
            .iter()
            .filter(|u| done.contains(&u.id))
            .fold((0, 0), |(h, a), u| {
                (h + u32::from(u.health), a + u32::from(u.armour))
            })
    }

    /// The maximum health of a living building: `level x (row + upgrades)`
    /// (`src: 0x008204B0 [decomp]`); under construction it grows with the work done, from
    /// [`UNBUILT_HEALTH`] (`src: 0x00873870 [decomp]` adds a step's share to maximum and health).
    /// `None` for anything that is not a living building with a row of some health.
    #[must_use]
    pub fn building_health_max(&self, id: EntityId) -> Option<f32> {
        let row = self.building_row(id)?;
        if !self.entity(id)?.alive || row.health == 0 {
            return None;
        }
        let (bonus, _) = self.upgrade_bonus(id, row);
        let full = f32::from(self.building_level(id)) * (u32::from(row.health) + bonus) as f32;
        match self.construction_progress(id) {
            Some((done, total)) if total > 0 => {
                Some((full * (done.min(total) as f32 / total as f32)).max(UNBUILT_HEALTH))
            }
            _ => Some(full),
        }
    }

    /// `(health, maximum)` of a living building.
    #[must_use]
    pub fn building_health(&self, id: EntityId) -> Option<(f32, f32)> {
        let max = self.building_health_max(id)?;
        let lost = self.building_hp.wounds.get(&id.0).map_or(0.0, |w| w.damage);
        Some(((max - lost).max(0.0), max))
    }

    /// The armour of a building: `level x (row + upgrades)` (`src: 0x008204B0 [decomp]`).
    #[must_use]
    pub fn building_armour(&self, id: EntityId) -> f32 {
        let Some(row) = self.building_row(id) else {
            return 0.0;
        };
        let (_, bonus) = self.upgrade_bonus(id, row);
        f32::from(self.building_level(id)) * (u32::from(row.armour) + bonus) as f32
    }

    /// An attack's entries rolled against a building (`src: 0x0088F4A0`, `0x0088EF20 [decomp]`):
    /// each entry draws `0..=trunc(max - min)` plus the minimum; a physical entry loses the
    /// armour, never below nothing. A melee blow takes the armour whole
    /// (`src: 0x0088F500`), an arrow takes it less the shooter's pierce (`src: 0x008C9EC0`).
    pub(crate) fn roll_on_building(
        &mut self,
        building: EntityId,
        damage: &[DamageRange],
        pierce: f32,
    ) -> Vec<(u8, f32)> {
        let armour = self.building_armour(building) * (1.0 - pierce);
        damage
            .iter()
            .map(|range| {
                let mut amount = roll_damage(self.rng_mut(), range.min, range.max);
                if range.kind == PHYSICAL {
                    amount = (amount - armour).max(0.0);
                }
                (range.kind, amount)
            })
            .collect()
    }

    /// One blow or arrow of `attack` on a building: rolled, then received. Answers the health
    /// taken, `None` for a building that cannot be hit.
    pub fn strike_building(
        &mut self,
        attacker: Option<EntityId>,
        building: EntityId,
        attack: &AttackEntry,
        pierce: f32,
    ) -> Option<f32> {
        self.building_health(building)?;
        let entries = self.roll_on_building(building, &attack.damage, pierce);
        self.damage_building(attacker, building, &entries)
    }

    /// The building's receive routine (`src: 0x008222A0 [decomp]`): the attacker's hooks edit the
    /// entries (`src: 0x00814620`), the entries of [`IGNORED_TYPES`] count nothing, the sum leaves
    /// the health, and a building at nothing is destroyed. Answers the health taken, `None` for
    /// a building that is not alive or has no health.
    pub fn damage_building(
        &mut self,
        attacker: Option<EntityId>,
        building: EntityId,
        entries: &[(u8, f32)],
    ) -> Option<f32> {
        let (health, _) = self.building_health(building)?;
        let hooks = attacker
            .and_then(|a| self.entity(a))
            .and_then(|e| e.stats.as_ref())
            .map(|s| s.attacker_hooks.clone())
            .unwrap_or_default();
        let nothing = FigureStats::from_values(0, 0, 0, 1, FigureClass::Other);
        let names = self.jobs.names.clone();
        let mut total = 0.0;
        for (kind, amount) in entries {
            let mut amount = *amount;
            for hook in &hooks {
                hook.apply(&mut amount, *kind, &names, &nothing);
            }
            if !IGNORED_TYPES.contains(kind) {
                total += amount;
            }
        }
        let taken = total.clamp(0.0, health);
        if total >= health {
            self.destroy_by(building, attacker);
        } else if total > 0.0 {
            let level = self.building_level(building);
            self.building_hp
                .wounds
                .entry(building.0)
                .or_insert(Wound { level, damage: 0.0 })
                .damage += total;
        }
        Some(taken)
    }

    /// A building leaves the world (`src: 0x00824BB0 [decomp]`): an unfinished one of an owner
    /// gives back part of its cost, its construction, queue, upgrades and rally point are
    /// dropped, and it stops counting. The engine keeps the dead record two seconds before it
    /// deletes it; the port takes it out at once.
    pub(crate) fn destroy_by(&mut self, building: EntityId, by: Option<EntityId>) -> bool {
        let Some(e) = self.entity(building) else {
            return false;
        };
        if !e.alive || e.class != EntityClass::Building {
            return false;
        }
        let (owner, rts, kind) = (e.owner.clone(), e.rts, e.kind);
        let mut refund = Vec::new();
        if let (Some(owner), true, Some((done, total))) =
            (owner, rts, self.construction_progress(building))
        {
            let percent = if total == 0 {
                100
            } else {
                (u64::from(done.min(total)) * 100 / u64::from(total)) as u32
            };
            let costs = self
                .economy
                .tables
                .as_deref()
                .and_then(|t| t.building(u16::try_from(kind).unwrap_or(0)))
                .map(|info| info.costs.clone())
                .unwrap_or_default();
            for (goods, amount) in costs {
                let back = refund_amount(amount, percent);
                if back > 0 {
                    self.inventory_mut()
                        .transfer_good(&owner, i32::from(goods), i32::from(back));
                    refund.push((goods, back));
                }
            }
        }
        self.economy.sites.remove(&building.0);
        self.economy.queues.remove(&building.0);
        self.economy.upgrades.remove(&building.0);
        self.economy.rally.remove(&building.0);
        self.building_hp.wounds.remove(&building.0);
        let gone = self.remove_entity(building);
        let tick = self.tick;
        self.building_hp.events.push(BuildingEvent::Destroyed {
            tick,
            building,
            by,
            refund,
        });
        gone
    }

    /// A finished upgrade recomputes a building's numbers; the health keeps its share of the
    /// maximum (`src: 0x00854CD0 [decomp]`). Call with the maximum from before the change.
    pub(crate) fn rescale_wound(&mut self, building: EntityId, old_max: Option<f32>) {
        let (Some(old), Some(new)) = (old_max, self.building_health_max(building)) else {
            return;
        };
        if let Some(wound) = self.building_hp.wounds.get_mut(&building.0) {
            if old > 0.0 {
                wound.damage *= new / old;
            }
        }
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(Wound { level, damage });
crate::codec::codec_enum!(BuildingEvent {
    0 => Destroyed { tick: tick, building: building, by: by, refund: refund },
});
crate::codec::codec_struct!(BuildingState { wounds, events });

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_refund_is_ninety_percent_of_the_cost_less_the_work_done_and_a_byte() {
        assert_eq!(refund_amount(100, 0), 90);
        assert_eq!(refund_amount(100, 50), 45);
        assert_eq!(refund_amount(100, 100), 0);
        // 500 x 90 % = 450, cut to a byte: 450 - 256.
        assert_eq!(refund_amount(500, 0), 194);
    }
}

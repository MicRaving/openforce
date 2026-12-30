// SPDX-License-Identifier: GPL-3.0-or-later
//! The learned units' death effects and the once-a-day midnight return (WORLD-01-5, UPGRADE-DEATH).
//!
//! Two unit upgrades change what happens when the upgraded figure dies (the death tail of
//! `deal_damage`, 0x006F4A57):
//!
//! - **Necromancer** (unit `0x50F`, trained instead of `0x236` while upgrade `0x22` is learned,
//!   RTS-01-37): the death appends an 8-byte record to the dying figure's **owner's midnight
//!   list** - the per-player vector at the player record's `+0x171` (push 0x006A1FB0, append
//!   0x006A5600; `this` = the player table + player * 0x188 + 0x171). The midnight pass inside
//!   the figure trigger (0x0070116A, gate 0x006ACEB0) consumes the list: every entry is erased as
//!   it is used, and a non-empty one spawns its unit again near where its record sits.
//! - **Warlock** (unit `0x512`, upgrade `0x24` from `0x238`): the death spawns one figure in his
//!   place at his own cell - the engine spawns it from the warlock's unit-map row
//!   (`Eng_Figure_Spell` kind `0xB`, effect 8) and re-kinds it to unit `0x503` (0x00700C45 with
//!   both flags 0: the unit id stamped, the stats kept). Chunk 2024's row `0x503` is the
//!   **Death Spider** (its `StringID` 22185; the game's text calls it a poison spider - the data
//!   decides). No list entry, no return: the spider is an ordinary army figure of the warlock's
//!   owner that lives until killed; nothing in the death path gives it a lifetime.
//!
//! The record is `{u16 unit, u16 creature, u16 x, u16 y}` (WORLD-01-5): `unit` is the unit-table
//! id the returned figure is stamped with (+0x28), `creature` the **CREATURE row (chunk 2005)**
//! the dying figure's body was made from - the figure's `+0x208` (0x006B25A0; the creation
//! stores the row's first word there, 0x006F6082 -> 0x006B68D0, and the production paths
//! 0x006F6781 / 0x006F7599 / 0x006D9290 pick the row for a unit id through the unit map
//! 0x0066E7C0). A monument production's record therefore carries the rune creature the body was
//! made from **at creation** - the upgraded unit's own `CreoID` is 0 and never appears - and a
//! rune change after the death changes nothing. `x`/`y` are the death cell. The return spawns a
//! **fresh** figure from that creature row: the row's full life and mana, the row's level, the
//! owner's - no lookup of the player's current rune - and the corpse of the death stays and rots
//! as any corpse, nothing links them.
//!
//! The list is saved in the player record of chunk `0x15` (a `u16` count then the 8-byte
//! records, writer 0x006A4720 / reader 0x006A2F40) - `sf-gamesave`'s `patch_players` /
//! `read_midnight_lists`.

use crate::effects::{kind as effect_kind, EffectAt};
use crate::figure::{figure_flags, Cell};
use crate::world::World;
use sf_view::FixedTime;

/// The upgraded necromancer (upgrade `0x22` learned, RTS-01-37): his death joins the midnight
/// list (0x006F4A57 -> 0x006A1FB0).
pub const NECROMANCER: u16 = 0x50F;
/// The upgraded warlock (upgrade `0x24`): his death spawns a spider.
pub const WARLOCK: u16 = 0x512;
/// The unit the dying warlock leaves (0x00700C45's stamp): chunk 2024 row `0x503`, "Death
/// Spider" (StringID 22185).
pub const DEATH_SPIDER: u16 = 0x503;

/// The spiral ring the return searches (`0x006CF130(0, 10)` -> 0x0074E9A0).
pub const RETURN_RING: u16 = 10;
/// The effect both spawns play (`Eng_Figure_Spell`'s sixth argument 8), 0x14 ticks.
pub const SPAWN_EFFECT: u16 = effect_kind::WORKER_APPEARS;
pub const SPAWN_EFFECT_TICKS: u32 = 0x14;

/// One 8-byte entry of a player's midnight list (0x006A1FB0's stack record).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MidnightRecord {
    /// The unit-table id the returned figure is stamped with (record word 0); 0 erases the
    /// entry without a spawn.
    pub unit: u16,
    /// The CREATURE row (chunk 2005) the body is built from (record word 1, the dying figure's
    /// `+0x208`, 0x006B25A0): the row's level, race and attribute bases are the fresh figure's.
    pub creature: u16,
    /// The stored start cell (words 2/3); the return searches around it.
    pub cell: Cell,
}

impl MidnightRecord {
    /// The 8 bytes chunk `0x15` carries: `unit, creature, x, y`, little-endian.
    pub fn to_bytes(self) -> [u8; 8] {
        let mut out = [0u8; 8];
        out[0..2].copy_from_slice(&self.unit.to_le_bytes());
        out[2..4].copy_from_slice(&self.creature.to_le_bytes());
        out[4..6].copy_from_slice(&self.cell.x.to_le_bytes());
        out[6..8].copy_from_slice(&self.cell.y.to_le_bytes());
        out
    }

    /// The inverse of [`MidnightRecord::to_bytes`].
    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < 8 {
            return None;
        }
        let u16_at = |at: usize| {
            u16::from_le_bytes([*b.get(at).unwrap_or(&0), *b.get(at + 1).unwrap_or(&0)])
        };
        Some(Self {
            unit: u16_at(0),
            creature: u16_at(2),
            cell: Cell::new(u16_at(4), u16_at(6)),
        })
    }
}

/// The day gate 0x006ACEB0: true at the exact midnight tick `(tick + 0x1068) % 0x3840 == 0`, or,
/// while a fixed time of day is set, when its `hour * minute == 0`. Ours never sets a fixed time
/// in the sim (the engine's clock-block bytes are not saved and not written in single player),
/// so the caller passes `None`.
pub fn midnight_due(tick: u64, fixed: Option<FixedTime>) -> bool {
    match fixed {
        Some(t) => u16::from(t.hour) * u16::from(t.minute) == 0,
        None => (tick + 0x1068).is_multiple_of(0x3840),
    }
}

impl World {
    /// The death tail's upgrade effects (0x006F4A57, after the Die job is set): the necromancer
    /// joins his owner's midnight list, the warlock leaves a spider. The condition is the dying
    /// figure's **unit id** - the upgraded unit exists only while its upgrade is learned
    /// (RTS-01-37 trains the replacement) - and an owner word that names a player (the engine's
    /// 0x00679530 read, non-zero; the unused slot's 0xFFFF is excluded with it).
    pub(crate) fn death_upgrade_effect(&mut self, index: u16) {
        let Some(f) = self.figure(index) else {
            return;
        };
        if f.is_free() {
            return;
        }
        let (unit, owner, cell, creature) = (f.unit_id, f.owner, f.cell, f.creature);
        if owner == 0 || owner == u16::MAX {
            return;
        }
        // The creature row the effects build from (0x006F4A57 reads the dying figure's +0x208,
        // 0x006B25A0). A figure without one - every record whose +518 was written before the
        // field existed (an old save of ours) - falls back to the player's rune creature, the
        // body a monument production of the same player would have used (the spec's deviation
        // note); the fallback is read once, here, so a later rune change still changes nothing.
        let creature = if creature != 0 {
            creature
        } else {
            let race = self.player_race(owner).unwrap_or(0);
            self.rune_creature(owner, race)
        };
        match unit {
            NECROMANCER => {
                // 0x006A1FB0: append {unit id, creature row, x, y} to the owner's list
                // (0x006A5600).
                self.rts
                    .midnight
                    .entry(owner)
                    .or_default()
                    .push(MidnightRecord {
                        unit,
                        creature,
                        cell,
                    });
            }
            WARLOCK => {
                self.spawn_death_spider(owner, cell, creature);
            }
            _ => {}
        }
    }

    /// The warlock's spawn (0x006F4A57's `0x512` block): the CREATURE row of the dying figure's
    /// `+0x208` (0x006686F0 - a row the table lacks, or the word 0, spawns nothing), then
    /// `Eng_Figure_Spell` at **his own cell** with his owner - only while the cell is in the
    /// world and no live figure stands on it (0x006790E0's cell-flag test; there is no search
    /// fallback: a blocked cell means no spider) - and the re-kind 0x00700C45(spider, 0x503, 0,
    /// 0): the unit id stamped, the stats kept.
    ///
    /// The spider's level, race and attribute bases are the **creature row's** (the engine's
    /// spawn reads the 77-byte row the record carries) - not the dying warlock's own attribute
    /// bases, which would carry everything that changed since his creation - dressed as the
    /// spider with [`UnitCatalog::dress_army_unit`] (the spider row's `CreoID` is 0).
    fn spawn_death_spider(&mut self, owner: u16, cell: Cell, creature: u16) {
        let Some((_, race)) = self
            .rts
            .catalog
            .as_ref()
            .and_then(|c| c.creatures.get(&creature))
            .copied()
        else {
            return; // 0x006686F0 with a row the table lacks: no spider
        };
        let free = !self.figures().any(|(_, f)| {
            !f.is_free()
                && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
                && f.cell == cell
        });
        if !self.grid.cell(cell).is_some() || !free {
            return;
        }
        let Some(units) = self.units.clone() else {
            return;
        };
        let mut f = self.creature_figure(creature, owner, race);
        f.cell = cell;
        f.destination = cell;
        // A fresh figure of the world, not a production body waiting inside.
        f.flags &= !figure_flags::RESERVED_ONLY;
        if !units.dress_army_unit(&mut f, DEATH_SPIDER) {
            f.unit_id = DEATH_SPIDER;
        }
        f.job.task = units.kind_of(DEATH_SPIDER);
        // FIG-JOB-47: the place step's armour share at the creature row's level.
        if let Some(base) = units.placed_armor_base(f.unit_id, f.level, self.engine_race(f.race)) {
            f.stats.armor.base = base;
        }
        let Some(slot) = self.free_slot() else {
            return;
        };
        self.insert(slot, f);
        self.start_idle(slot);
        let at = EffectAt::Figure(slot);
        self.add_visual_effect(SPAWN_EFFECT, 0, at, at, SPAWN_EFFECT_TICKS);
    }

    /// The midnight pass (0x0070116A's first extra block, gate 0x006ACEB0): per player in use,
    /// walk the midnight list and erase every entry as it is used. A record with unit id 0 is
    /// erased without a spawn; the army-cap gate (`army_count` at [`World::army_cap_of`],
    /// 0x00728310 against the level row of 0x0066EB10, called with the literal side **1** - the
    /// dark side, races 4..=6, whatever race the player plays, WORLD-01-5) ends the walk - the
    /// remaining entries wait for the next midnight; a CREATURE row the table lacks, or no free
    /// standing cell in
    /// the stored cell's sector within the spiral ring {0, 10} (0x0074E9A0), erase the entry
    /// without a spawn. The spawn is a fresh figure built from the record's creature row and
    /// stamped with its unit id (0x00700C45(spider, word 0, 0, 0)), the owner's, that plays the
    /// materialise effect 8; the engine's army counter (0x00727F20) is ours a live scan.
    pub(crate) fn midnight_pass(&mut self) {
        if !midnight_due(self.tick, None) {
            return;
        }
        let mut lists = std::mem::take(&mut self.rts.midnight);
        for (player, list) in lists.iter_mut() {
            let player = *player;
            let mut kept: Vec<MidnightRecord> = Vec::new();
            let mut entries = std::mem::take(list);
            while let Some(record) = entries.first().copied() {
                entries.remove(0);
                if record.unit == 0 {
                    continue; // erased without a spawn
                }
                // 0x0070116A's only call to the gate is `FUN_00728310(player, 1)`: the side
                // index of the counter word (0x006A2900) and of the level byte (0x006A28B0,
                // +0x14F + side). Side 1 is the dark side (races 4..=6: troll, orc, dark elf;
                // 0x006ACB70), so the gate counts and caps only the dark-side army of every
                // player, whatever race the player plays (WORLD-01-5).
                let side = 1;
                if self.army_count(player, side) >= self.army_cap_of(player, side) {
                    // The gate ends the walk: this entry and the ones after it stay.
                    kept.push(record);
                    break;
                }
                let Some(cell) = self.midnight_return_cell(record) else {
                    continue; // no row, or no free cell: erased without a spawn
                };
                if let Some(slot) = self.midnight_spawn(player, record, cell) {
                    let at = EffectAt::Figure(slot);
                    self.add_visual_effect(SPAWN_EFFECT, 0, at, at, SPAWN_EFFECT_TICKS);
                }
            }
            kept.extend(entries);
            *list = kept;
        }
        lists.retain(|_, list| !list.is_empty());
        self.rts.midnight = lists;
    }

    /// The return's free cell (0x0074E9A0): the CREATURE row of the record's word 1 must exist
    /// (0x006686F0 - the word 0 and an absent row both fail), and the cell is the first free
    /// standing place in the stored cell's sector within the spiral ring {0, 10}.
    fn midnight_return_cell(&self, record: MidnightRecord) -> Option<Cell> {
        // The creature row must exist (0x006686F0).
        self.rts
            .catalog
            .as_ref()
            .and_then(|c| c.creatures.get(&record.creature))?;
        let sector = self.grid.cell(record.cell).map_or(0, |c| c.sector);
        self.free_standing_place(record.cell, 0, RETURN_RING, sector)
    }

    /// The return's fresh figure: built from the CREATURE row of the record's word 1 (the
    /// engine's `Eng_Figure_Spell` from the 77-byte row 0x006686F0 copied: the row's level,
    /// race and attribute bases, full life and mana), then dressed as the record's unit id
    /// (0x00700C45's stamp: the unit id, the unit row's armour and equipment). No rune lookup:
    /// the necromancer comes back with the body he was created with, however the player's rune
    /// board has changed since.
    fn midnight_spawn(&mut self, player: u16, record: MidnightRecord, cell: Cell) -> Option<u16> {
        let units = self.units.clone()?;
        let race = self
            .rts
            .catalog
            .as_ref()
            .and_then(|c| c.creatures.get(&record.creature))
            .map_or(0, |&(_, race)| race);
        let mut f = self.creature_figure(record.creature, player, race);
        f.cell = cell;
        f.destination = cell;
        // A fresh figure of the world, not a production body waiting inside.
        f.flags &= !figure_flags::RESERVED_ONLY;
        if !units.dress_army_unit(&mut f, record.unit) {
            f.unit_id = record.unit;
        }
        f.job.task = units.kind_of(record.unit);
        // FIG-JOB-47: the place step's armour share at the creature row's level.
        if let Some(base) = units.placed_armor_base(f.unit_id, f.level, self.engine_race(f.race)) {
            f.stats.armor.base = base;
        }
        let slot = self.free_slot()?;
        self.insert(slot, f);
        self.start_idle(slot);
        Some(slot)
    }
}

#[cfg(test)]
mod tests;

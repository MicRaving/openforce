// SPDX-License-Identifier: GPL-3.0-or-later
//! Dispels, mana and life shifting, Conservation, Meditation, Reinforcement and the detections
//! (SPELL-01-T2 "Magic").

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// src/internal/handlers/sf_spelleffect_handlers.cpp: the Conservation effect (its shield key and
// 20-tick check interval).

use super::{alive, key, ms_to_ticks, slot_flags, HAS_SPELLS};
use crate::effects::{kind as fx, EffectAt};
use crate::figure::Cell;
use crate::world::World;

/// The spell-data key of Conservation's shield (SFSF `SPELL_CONSERVATION_SHIELD`).
pub(crate) const CONSERVATION_SHIELD: u8 = 0x31;

/// Conservation's check interval in ticks (SFSF `effect_conservation`: 20).
const CONSERVATION_TICKS: u16 = 20;

/// The aura lines a Dispel White Aura takes (0x0072AF00) and a Dispel Black Aura (0x0072AEC0).
pub(crate) const WHITE_AURAS: [u16; 10] =
    [0x66, 0x68, 0xC0, 0x67, 0x6B, 0x6E, 0x6F, 0x71, 0x72, 0x73];
pub(crate) const BLACK_AURAS: [u16; 7] = [0x62, 0x5F, 0x5B, 0x5E, 0x61, 0x59, 0x58];
/// What a detection found (Detect Magic / Detect Metal): the minimap ping the engine sends
/// (0x006C3D60, event 0x29..0x2C) for an object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Detection {
    pub tick: u64,
    /// The ping: 0x2B / 0x2C (magic), 0x29 / 0x2A (metal).
    pub ping: u8,
    /// The player who sees it.
    pub owner: u16,
    pub cell: Cell,
}

/// The dispel's level bands (0x007353D0 / 0x00735680): a level at or below `Params[0]` ends the
/// aura, `Params[1]` and `Params[2]` end it only when the draw is above 70 / 90 (a draw at or
/// below keeps it); above `Params[2]` nothing ends and no draw is made.
fn dispel_bands(rng: &mut crate::rng::GameRng, row: &super::SpellRow, level: u32) -> bool {
    if level <= row.param(0) {
        true
    } else if level <= row.param(1) {
        u32::from(rng.draw(100)) > 70
    } else if level <= row.param(2) {
        u32::from(rng.draw(100)) > 90
    } else {
        false
    }
}

/// The aura lines (0x0072AE20).
pub(crate) const AURA_LINES: [u16; 20] = [
    0x62, 0x5F, 0x5B, 0x5E, 0x61, 0x59, 0x58, 0x66, 0x68, 0xC0, 0x67, 0x6B, 0x6E, 0x6F, 0x71, 0x72,
    0x73, 0x81, 0x7F, 0x83,
];

/// The five aura lines `Eng_spell_IsAuraSpell` (0x0072AE20) leaves out and the handle-r's
/// line switch takes instead (0xDF = 223, 0xE1..=0xE4 = 225..=228, "Aura Siege
/// Human/Elf/Orc/Troll/Darkelf", 20 rows each): their pulse walks **buildings**, not figures
/// (SPELL-01-33, 0x0072FD40).
pub const SIEGE_AURA_LINES: [u16; 5] = [0xDF, 0xE1, 0xE2, 0xE3, 0xE4];

impl World {
    /// Whether a dispel keeps `caster` from casting an aura of `line` (job 7, 0x006E7170): a white
    /// aura while it carries Dispel White Aura (line 0x60), a black one under Dispel Black Aura
    /// (0x70). The cast then shows a resist of 10 ticks instead.
    pub(crate) fn aura_blocked(&self, caster: u16, line: u16) -> bool {
        (WHITE_AURAS.contains(&line) && self.has_spell_line(caster, 0x60))
            || (BLACK_AURAS.contains(&line) && self.has_spell_line(caster, 0x70))
    }

    /// An aura ordered while one runs (the cast order, 0x006FB310 -> 0x006FB07A): the figure's
    /// first running aura ends (EndSpell).
    pub(crate) fn end_running_aura(&mut self, caster: u16, spell: u16) {
        let line = self.handlers.spells.row(spell).map_or(0, |r| r.line);
        let running = self
            .figure(caster)
            .is_some_and(|f| f.has_flag(super::AURA_RUNNING));
        if !running || !AURA_LINES.contains(&line) {
            return;
        }
        let table = &self.handlers.spell_table;
        let aura = table
            .on_figure(caster)
            .iter()
            .copied()
            .find(|i| table.get(*i).is_some_and(|s| AURA_LINES.contains(&s.line)));
        if let Some(aura) = aura {
            self.end_spell_because(aura, super::end_reason::REPLACED);
            self.spell_done(aura);
        }
    }

    /// Dispel White Aura (0x00735680) and Dispel Black Aura (0x007353D0): an enemy of the caster
    /// other than itself. The first run shows a hit for `Params[3]` ms and sets the countdown
    /// to it; the first aura of the kind on the target, of level L (its first requirement), ends
    /// (EndSpell) when `L <= Params[0]`, unless `roll(100) <= 70` when `L <= Params[1]`, unless
    /// `<= 90` when `L <= Params[2]`; a roll that keeps it, or a level above, ends the dispel.
    /// The second run ends it.
    pub(super) fn dispel(&mut self, index: u16, white: bool) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        let hostile = target != caster
            && match (self.figure(caster), self.figure(target)) {
                (Some(c), Some(t)) => self.enemies(c, t),
                _ => false,
            };
        if !hostile {
            self.spell_done(index);
            return;
        }
        if self.add_key(index, key::AUX_TICKS, 1) != 1 {
            self.spell_done(index);
            return;
        }
        let lasts = ms_to_ticks(row.param(3));
        self.set_to_do(index, u16::try_from(lasts).unwrap_or(u16::MAX), false);
        self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, lasts);
        let lines: &[u16] = if white { &WHITE_AURAS } else { &BLACK_AURAS };
        let aura = {
            let table = &self.handlers.spell_table;
            table
                .on_figure(target)
                .iter()
                .copied()
                .find(|i| table.get(*i).is_some_and(|s| lines.contains(&s.line)))
        };
        let Some(aura) = aura else {
            // No aura of the dispel's side on the target: the bands still run, against the level
            // table's value for the target's level (0x007353D0's tail: 0x0066EF60 looks the
            // level up in chunk 2048 and answers that row's `AbilityMax`, `FIG-STAT-05`). A band
            // that ends deletes the dispel at once (the engine's Done); a kept one leaves it to
            // run out on its second run. With the target's level above `Params[2]` no draw is
            // made, so the stream stays where it was.
            let target_level = self.figure(target).map_or(0, |f| f.level);
            let level = self
                .xp
                .catalog
                .as_ref()
                .map_or(0, |c| c.ability_max_at_most(target_level));
            let level = u32::from(level);
            let ends = dispel_bands(&mut self.rng, &row, level);
            self.note(
                &slot,
                target,
                "aura level",
                i64::from(level),
                "no aura: the level table's AbilityMax",
            );
            // A passed band has no aura to end (the dispel runs out on its second run); a kept
            // band reaches the engine's slot delete (0x0072A730), which ends the dispel at once.
            if !ends {
                self.spell_done(index);
            }
            return;
        };
        let level = self
            .handlers
            .spell_table
            .get(aura)
            .and_then(|s| self.handlers.spells.row(s.spell))
            .map_or(0, |r| u32::from(r.requirements[0][2]));
        let ends = dispel_bands(&mut self.rng, &row, level);
        let (aura_spell, aura_line) = self
            .handlers
            .spell_table
            .get(aura)
            .map_or((0, 0), |s| (s.spell, s.line));
        let ends = self
            .handlers
            .script
            .dispel(aura, aura_spell, aura_line, target, white, ends);
        self.note(
            &slot,
            target,
            "aura level",
            i64::from(level),
            "vs Params[0..3]",
        );
        if ends {
            self.end_spell_because(aura, super::end_reason::REPLACED);
            self.spell_done(aura);
            return;
        }
        self.spell_done(index);
    }

    /// Disenchant (0x00735180): a summoned figure (task 12) that is no illusion and has a master,
    /// below level `Params[0]`, that fails the roll shows a hit of 25 ticks, is provoked and loses
    /// its master; otherwise a resist and the provocation.
    pub(super) fn disenchant(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        let Some(t) = self.figure(target).cloned() else {
            self.spell_done(index);
            return;
        };
        if t.job.task == 12 && t.flags & super::illusion::ILLUSION == 0 && t.master != 0 {
            if u32::from(t.level) < row.param(0) && !self.resist_roll(&slot, target) {
                self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, 25);
                self.spell_aggro(caster, target);
                if let Some(f) = self.figure_mut(target) {
                    f.master = 0;
                    f.flags &= !crate::figure::figure_flags::FOLLOW;
                }
                self.push_resolved(caster, target, slot.spell, false, 0);
            } else {
                self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
                self.spell_aggro(caster, target);
                self.push_resolved(caster, target, slot.spell, true, 0);
            }
        }
        self.spell_done(index);
    }

    /// Meditation (0x00740600): on the caster itself, a hit of 25 ticks and its mana is full
    /// (0x006B6CB0 with 0: no mana used).
    pub(super) fn meditation(&mut self, index: u16) {
        let Some((slot, _row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        if Self::caster_of(&slot) == target {
            self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, 25);
            if let Some(f) = self.figure_mut(target) {
                f.stats.mana.set_used(0);
            }
        }
        self.spell_done(index);
    }

    /// Conservation (SFSF `effect_conservation`, 0x00733130): the first run (after Refresh)
    /// keeps a shield of `Params[0]`, marks the target (flags 0x60, slot flags 6) with an endless
    /// hit, and looks again every 20 ticks; it holds while the shield lasts and the count is at
    /// most `Params[1] * 10 / 20000 - 1`. Blows are taken from the shield (the damage phase).
    pub(super) fn conservation(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let n = self.add_key(index, key::AUX_TICKS, 1);
        if n == 1 {
            if !self.refresh(index) {
                self.spell_done(index);
                return;
            }
            self.set_key(index, CONSERVATION_SHIELD, row.param(0));
            self.or_figure_flags(target, super::SHIELDED | HAS_SPELLS);
            self.or_slot_flags(
                index,
                slot_flags::CHECK_SPELLS_BEFORE_JOB2 | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
            );
            self.set_to_do(index, CONSERVATION_TICKS, false);
            let glow = self.add_visual_effect(
                fx::SPELL_HIT_TARGET,
                slot.spell,
                EffectAt::Nothing,
                EffectAt::Figure(target),
                0,
            );
            self.set_key(index, key::EFFECT_INDEX, glow);
            return;
        }
        let shield = slot.get(CONSERVATION_SHIELD);
        let runs = (row.param(1).wrapping_mul(10) / 20_000).saturating_sub(1);
        if shield != 0 && n <= runs {
            self.set_to_do(index, CONSERVATION_TICKS, false);
            return;
        }
        self.end_conservation(index);
    }

    /// Conservation lets go: the marks, the glow, the slot.
    pub(super) fn end_conservation(&mut self, index: u16) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        if let Some(t) = slot.target.figure_index() {
            self.let_go(
                index,
                t,
                slot_flags::CHECK_SPELLS_BEFORE_JOB2 | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
            );
        }
        self.stop_slot_glow(&slot);
        self.spell_done(index);
    }

    /// Shift Mana (0x00746F70, target kind 5) and Shift Life (0x0072D880): what the caster lacks
    /// (mana used / life used) is shared among its friends within `Params[0]`: each gives up to
    /// an even share of what is still missing (a friend short of it gives what it has; Shift
    /// Life leaves it one life), shown by a hit of 25 ticks; the share is recomputed when a
    /// friend gave less.
    pub(super) fn shift(&mut self, index: u16, life: bool) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let caster = Self::caster_of(&slot);
        let Some(row) = self.handlers.spells.row(slot.spell).cloned() else {
            self.spell_done(index);
            return;
        };
        if (!life && slot.target.kind != 5) || slot.target.kind == 0 {
            self.spell_done(index);
            return;
        }
        let Some(c) = self.figure(caster).cloned() else {
            self.spell_done(index);
            return;
        };
        let lacking = |w: &World| {
            w.figure(caster).map_or(0, |f| {
                u32::from(if life {
                    f.stats.life.used
                } else {
                    f.stats.mana.used
                })
            })
        };
        if lacking(self) == 0 {
            self.spell_done(index);
            return;
        }
        let friends: Vec<u16> = self
            .figures_within(c.cell, row.param16(0))
            .into_iter()
            .filter(|f| {
                *f != caster
                    && self
                        .figure(*f)
                        .is_some_and(|t| alive(t) && self.friends(&c, t))
            })
            .collect();
        let mut left = friends.len() as u32;
        if left == 0 {
            self.spell_done(index);
            return;
        }
        let mut share = lacking(self) * 100 / left / 100;
        for f in friends {
            let has = self.figure(f).map_or(0, |t| {
                if life {
                    t.stats.life.current().max(0) as u32
                } else {
                    t.stats.mana.current().max(0) as u32
                }
            });
            let give = if has < share {
                if life {
                    has.saturating_sub(1)
                } else {
                    has
                }
            } else {
                share
            };
            if give != 0 {
                self.spell_effect(fx::SPELL_HIT_TARGET, &slot, f, 25);
                if life {
                    if let Some(t) = self.figure_mut(f) {
                        let used = t.stats.life.used.saturating_add(give as u16);
                        t.stats.life.set_used(used);
                    }
                    if let Some(t) = self.figure_mut(caster) {
                        let used = t.stats.life.used.saturating_sub(give as u16);
                        t.stats.life.set_used(used);
                    }
                } else {
                    self.change_mana_used(f, give as i32);
                    self.change_mana_used(caster, -(give as i32));
                }
            }
            left -= 1;
            if give < share && left != 0 {
                share = lacking(self) * 100 / left / 100;
            }
        }
        self.spell_done(index);
    }

    /// Reinforcement (0x00744170, a position spell): the caster's owner's first claimed monument
    /// other than a bindstone (0x301) or a hero monument (0x309), else its first hero monument,
    /// is where every figure of that owner within `Params[0]` of the position goes, to a free
    /// cell beside it, with a hit of 25 ticks where it stood and on it.
    pub(super) fn reinforcement(&mut self, index: u16) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let (Some(row), Some(at)) = (
            self.handlers.spells.row(slot.spell).cloned(),
            self.target_cell(&slot)
                .filter(|_| matches!(slot.target.kind, 4 | 5)),
        ) else {
            self.spell_done(index);
            return;
        };
        let caster = Self::caster_of(&slot);
        let owner = self.figure(caster).map_or(0, |f| f.owner);
        let kind_at = |w: &World, cell: Cell| {
            w.rts
                .objects
                .specials
                .iter()
                .find(|s| s.cell == cell)
                .map_or(0, |s| s.kind)
        };
        let owned: Vec<(Cell, u16)> = self
            .claimed_monuments
            .iter()
            .filter(|m| m.player == owner)
            .map(|m| (m.cell, kind_at(self, m.cell)))
            .collect();
        let goal = owned
            .iter()
            .find(|(_, k)| *k != 0x301 && *k != 0x309)
            .or_else(|| owned.iter().find(|(_, k)| *k == 0x309))
            .map(|(c, _)| *c);
        let Some(goal) = goal else {
            self.spell_done(index);
            return;
        };
        let movers: Vec<u16> = self
            .figures_within(at, row.param16(0))
            .into_iter()
            .filter(|f| {
                // A tower's shooter stays on its tower (RTS-01-13).
                self.figure(*f)
                    .is_some_and(|t| alive(t) && t.owner == owner && !t.is_immobile())
            })
            .collect();
        for f in movers {
            let Some(cell) = self.spawn_cell(goal, &[]) else {
                continue;
            };
            let from = self.figure(f).map_or(Cell::default(), |t| t.cell);
            self.cell_effect(fx::SPELL_HIT_TARGET, &slot, from, 25);
            self.spell_effect(fx::SPELL_HIT_TARGET, &slot, f, 25);
            self.clear_route(f);
            if let Some(t) = self.figure_mut(f) {
                t.cell = cell;
                t.destination = cell;
            }
        }
        self.spell_done(index);
    }

    /// Detect Magic (0x00734A20) / Detect Metal (0x00734CB0): a hit of 20 ticks on the caster's
    /// cell (Metal: the target's) and a minimap ping for every map object within `Params[0]` of
    /// the caster of the types 0x580.. (0x2C) and 0x500.. (0x2B) for magic, 0x600.. (0x29) and
    /// 0x680.. (0x2A) for metal (each range 0x80 wide). The sim keeps the gatherable objects and
    /// the specials only, so a detection finds what those hold.
    pub(super) fn detect(&mut self, index: u16, metal: bool) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let caster = Self::caster_of(&slot);
        let (Some(row), Some(c)) = (
            self.handlers.spells.row(slot.spell).cloned(),
            self.figure(caster).cloned(),
        ) else {
            self.spell_done(index);
            return;
        };
        let shown = if metal {
            self.target_cell(&slot).unwrap_or(c.cell)
        } else {
            c.cell
        };
        self.cell_effect(fx::SPELL_HIT_TARGET, &slot, shown, 20);
        let radius = row.param16(0);
        let ping = |kind: u16| -> Option<u8> {
            let lo = |base: u16| kind.wrapping_sub(base) < 0x80;
            if metal {
                if lo(0x600) {
                    Some(0x29)
                } else if lo(0x680) {
                    Some(0x2A)
                } else {
                    None
                }
            } else if lo(0x580) {
                Some(0x2C)
            } else if lo(0x500) {
                Some(0x2B)
            } else {
                None
            }
        };
        let mut found = Vec::new();
        for r in self.rts.objects.resources.values() {
            if super::flight_distance(c.cell, r.cell) <= u32::from(radius) {
                if let Some(p) = ping(r.kind) {
                    found.push((p, r.cell));
                }
            }
        }
        for s in &self.rts.objects.specials {
            if super::flight_distance(c.cell, s.cell) <= u32::from(radius) {
                if let Some(p) = ping(s.kind) {
                    found.push((p, s.cell));
                }
            }
        }
        let tick = self.tick;
        for (p, cell) in found {
            self.handlers.spell_table.detections.push(Detection {
                tick,
                ping: p,
                owner: c.owner,
                cell,
            });
        }
        self.spell_done(index);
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
    use crate::rng::GameRng;
    use crate::spells::SpellRow;

    /// Dispel Black Aura's shipped row parameters (`P0..P2` the level bands, `P3` the ms).
    fn row() -> SpellRow {
        let mut row = SpellRow::pain();
        row.params[0] = 0;
        row.params[1] = 1;
        row.params[2] = 2;
        row.params[3] = 20_000;
        row
    }

    #[test]
    fn a_level_within_the_first_band_ends_without_a_draw() {
        let mut rng = GameRng::from_words(1, 2, 3);
        let before = rng;
        assert!(dispel_bands(&mut rng, &row(), 0));
        assert_eq!(rng, before, "no draw below Params[0]");
    }

    #[test]
    fn the_two_rolled_bands_keep_on_a_low_draw_and_end_on_a_high_one() {
        // Band 2 (Params[1] = 1): a draw at or below 70 keeps the aura, above 70 ends it.
        let mut kept = 0;
        let mut ended = 0;
        for a in 0..60u16 {
            for b in 0..60u16 {
                let words = (
                    a.wrapping_mul(1973).wrapping_add(11),
                    b.wrapping_mul(7919).wrapping_add(3),
                    0x5A5A,
                );
                let mut rng = GameRng::from_words(words.0, words.1, words.2);
                let probe = rng.draw(100);
                let mut rng = GameRng::from_words(words.0, words.1, words.2);
                let ends = dispel_bands(&mut rng, &row(), 1);
                assert_eq!(ends, probe > 70, "{words:?}: the band follows the draw");
                if ends {
                    ended += 1;
                } else {
                    kept += 1;
                }
            }
        }
        assert!(
            kept > 0 && ended > 0,
            "both outcomes: {kept} kept, {ended} ended"
        );
        // Band 3 (Params[2] = 2) tolerates a draw up to 90.
        let mut ended = 0;
        for a in 0..60u16 {
            let words = (a.wrapping_mul(40_241).wrapping_add(7), 0x1234, a);
            let mut rng = GameRng::from_words(words.0, words.1, words.2);
            let probe = rng.draw(100);
            let mut rng = GameRng::from_words(words.0, words.1, words.2);
            let ends = dispel_bands(&mut rng, &row(), 2);
            assert_eq!(ends, probe > 90, "{words:?}");
            if ends {
                ended += 1;
            }
        }
        assert!(ended > 0, "the 90 % band ends sometimes");
    }

    #[test]
    fn a_level_above_the_last_band_ends_nothing_and_draws_nothing() {
        let mut rng = GameRng::from_words(1, 2, 3);
        let before = rng;
        assert!(!dispel_bands(&mut rng, &row(), 3));
        assert_eq!(rng, before, "above Params[2] the stream stays put");
    }

    #[test]
    fn the_level_table_lookup_takes_the_row_at_or_below() {
        // 0x0066EF60: the largest row level at or below the level, its `AbilityMax` byte.
        let mut catalog = crate::experience::XpCatalog::default();
        catalog.insert_ability_max(1, 1);
        catalog.insert_ability_max(2, 2);
        catalog.insert_ability_max(5, 4);
        assert_eq!(catalog.ability_max_at_most(1), 1);
        assert_eq!(catalog.ability_max_at_most(3), 2, "the largest row below 3");
        assert_eq!(catalog.ability_max_at_most(5), 4);
        assert_eq!(catalog.ability_max_at_most(9), 4, "no row above 5");
        assert_eq!(catalog.ability_max_at_most(0), 0, "no row at or below 0");
    }
}

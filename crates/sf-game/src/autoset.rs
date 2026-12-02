// SPDX-License-Identifier: GPL-3.0-or-later
//! The character window's one-click auto-set (UIG-03): the button `btAutoSet` spends every
//! attribute and ability point towards the level's recommended sheet.
//!
//! src: `CUiCCharInfo::FOnGetAutoSetClick` `0x009AA210` [decomp]:
//! * the seven base attributes (Strength, Stamina, Dexterity, Agility, Intelligence, Wisdom,
//!   Charisma - the window's order) are walked in that order; for each, the target is the byte
//!   `0x00BFFD67[level + (build * 7 + attribute) * 50]` and the difference to the hero's base is
//!   sent as that many one-point raise messages (0x1F87), so the pool empties along the way;
//! * then the ten ability slots of the build's plan for the level are walked
//!   (`0x00D0097A[(build * 50 + level) * 30]`, ten `{school, specialisation, level}`): first the
//!   school lines (`specialisation == 0`), then the specialisations. A line the hero has is raised
//!   `target - current` times; a line it does not have is learned and then raised to the target.
//!
//! The `build` is the session's creation-kit index (the GameInfo byte at `+0x220` that
//! `0x00576760` writes from the pre-load screen's choice and `0x00576550` saves): the picked
//! predefined hero's place in its list, 0 for a created hero (UI-01-305). The plans of all six builds are written
//! by the engine's startup code (the image file alone holds build 0; UI-01-313).

#[path = "autoset_tables.rs"]
mod tables;

use crate::stats::AttributeId;
use crate::World;

/// The build a game without a creation kit uses: build 0, the sheet whose level-1 attributes are
/// Fire Warrior's (`pdc_01`) and whose ability plan at level 1 is `[7,0,1] [7,1,1]` - the slots of
/// the campaign avatar the T-001 trace played (`PLAY-01-09`, `FIG-STAT-T5`).
pub const CAMPAIGN_BUILD: u8 = 0;

/// The seven base attributes in the auto-set table's order (`0x009AA210`'s walk over the window's
/// stats): Strength, Stamina, Dexterity, Agility, Intelligence, Wisdom, Charisma.
pub const SHEET_ORDER: [AttributeId; 7] = [
    AttributeId::Strength,
    AttributeId::Stamina,
    AttributeId::Dexterity,
    AttributeId::Agility,
    AttributeId::Intelligence,
    AttributeId::Wisdom,
    AttributeId::Charisma,
];

// The seven attribute names of [`SHEET_ORDER`] are the ones the table's level-1 column lines up
// with (`pdc_01`'s 25/25/30/25/40/35/25), so the table's attribute index is this order's index.

/// What an auto-set click did: the points it spent, per kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AutoSetReport {
    pub stat_points: u16,
    pub ability_points: u16,
}

impl AutoSetReport {
    pub fn total(self) -> u16 {
        self.stat_points.saturating_add(self.ability_points)
    }
}

/// The target of `attribute` (a [`SHEET_ORDER`] index) at `level` for `build`, from the ramps.
pub fn attribute_target(build: u8, attribute: usize, level: u8) -> Option<u8> {
    let ramps = tables::ATTRIBUTE_TARGETS.get(usize::from(build))?;
    let ramp = ramps.get(attribute)?;
    let level = level.max(1);
    let mut value = None;
    for (from, v) in *ramp {
        if *from <= level {
            value = Some(*v);
        } else {
            break;
        }
    }
    value
}

/// The plan's slots for `build` at `level`: `(school, specialisation, level)`.
pub fn ability_plan(build: u8, level: u8) -> &'static [(u8, u8, u8)] {
    tables::ABILITY_PLANS
        .get(usize::from(build))
        .and_then(|levels| levels.get(usize::from(level)))
        .copied()
        .unwrap_or(&[])
}

impl World {
    /// The character window's auto-set click (`btAutoSet`, 0x009AA210): spend every attribute
    /// point towards the level's target sheet of `build`, then every ability point towards its
    /// plan - the school lines first, then their specialisations. Returns what it spent.
    pub fn auto_set_points(&mut self, owner: u16, build: u8) -> AutoSetReport {
        let mut report = AutoSetReport::default();
        // The store is keyed by the player (`XpState::hero`), not by a figure slot.
        let Some(progress) = self.xp.hero(owner) else {
            return report;
        };
        let level = progress.level.max(1);
        // The avatar figure that holds the attributes (the same one the window shows).
        let Some(avatar) = self.avatar_of(owner) else {
            return report;
        };
        for (index, id) in SHEET_ORDER.iter().enumerate() {
            let Some(target) = attribute_target(build, index, level) else {
                continue;
            };
            let base = self
                .figure(avatar)
                .map(|f| f.stats.get(*id).base)
                .unwrap_or(0);
            // The engine sends the difference as one-point raise messages through the window's
            // own handler; a pool that empties first simply refuses the rest.
            let mut want = u16::from(target).saturating_sub(base);
            while want > 0 {
                if !self.spend_stat_point(owner, *id) {
                    break;
                }
                report.stat_points = report.stat_points.saturating_add(1);
                want -= 1;
            }
        }
        // The plan's school lines, then its specialisations (the two walks of 0x009AA210).
        let plan = ability_plan(build, level);
        for specs in [false, true] {
            for (school, spec, target) in plan.iter().copied() {
                if (spec != 0) != specs {
                    continue;
                }
                let slot = self
                    .xp
                    .abilities(owner)
                    .and_then(|slots| slots.iter().position(|a| a[0] == school && a[1] == spec));
                match slot {
                    Some(slot) => {
                        let current = self
                            .xp
                            .abilities(owner)
                            .and_then(|slots| slots.get(slot).copied())
                            .map_or(0, |a| a[2]);
                        let mut want = target.saturating_sub(current);
                        while want > 0 {
                            if !self.spend_ability_point(owner, slot) {
                                break;
                            }
                            report.ability_points = report.ability_points.saturating_add(1);
                            want -= 1;
                        }
                    }
                    None => {
                        // A line the hero has not begun: the learn spends the first point, then
                        // the raises go up to the target level.
                        if self.spend_ability_point_learning(owner, school, spec) {
                            report.ability_points = report.ability_points.saturating_add(1);
                            let mut want = target.saturating_sub(1);
                            while want > 0 {
                                let Some(slot) = self.xp.abilities(owner).and_then(|slots| {
                                    slots.iter().position(|a| a[0] == school && a[1] == spec)
                                }) else {
                                    break;
                                };
                                if !self.spend_ability_point(owner, slot) {
                                    break;
                                }
                                report.ability_points = report.ability_points.saturating_add(1);
                                want -= 1;
                            }
                        }
                    }
                }
            }
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_targets_come_from_the_engines_ramps() {
        // Build 0, level 1: the Fire Warrior sheet the campaign's avatar starts from.
        assert_eq!(
            [0, 1, 2, 3, 4, 5, 6].map(|i| attribute_target(0, i, 1)),
            [25, 25, 30, 25, 40, 35, 25].map(Some)
        );
        // The ramps rise with the level and stop at the shipped caps.
        assert_eq!(attribute_target(0, 4, 1), Some(40));
        assert_eq!(attribute_target(0, 4, 6), Some(45));
        assert_eq!(attribute_target(0, 4, 29), Some(95));
        assert_eq!(attribute_target(0, 4, 50), Some(95));
        // Every level 1..=50 has a target for every build and attribute.
        for build in 0..6u8 {
            for attribute in 0..7 {
                for level in 1..=50u8 {
                    assert!(
                        attribute_target(build, attribute, level).is_some(),
                        "build {build}, attribute {attribute}, level {level}"
                    );
                }
            }
        }
    }

    /// All six builds have a plan for the levels 1..=49: the engine's startup code writes them
    /// (round 26, ui28). It replaces `the_plan_is_the_black_mages_and_only_build_zero_has_one`,
    /// retired because it asserted the incomplete read of the image file.
    #[test]
    fn every_build_has_a_plan_for_every_level() {
        assert_eq!(ability_plan(0, 1), &[(7, 0, 1), (7, 1, 1)]);
        assert_eq!(
            ability_plan(0, 2),
            &[(7, 0, 1), (7, 1, 1), (1, 0, 1), (1, 2, 1)]
        );
        assert_eq!(
            ability_plan(0, 4).iter().find(|s| s.0 == 7).copied(),
            Some((7, 0, 2))
        );
        assert_eq!(ability_plan(1, 1), &[(2, 0, 1), (2, 1, 1)]);
        assert_eq!(ability_plan(2, 1), &[(3, 0, 1), (3, 1, 1)]);
        for build in 0..6u8 {
            for level in 1..=49u8 {
                let plan = ability_plan(build, level);
                assert!(!plan.is_empty(), "build {build}, level {level}");
                assert!(plan
                    .iter()
                    .all(|&(school, spec, to)| (1..=7).contains(&school) && spec <= 4 && to > 0));
            }
        }
        assert!(ability_plan(0, 50).is_empty(), "past the filled levels");
    }
}

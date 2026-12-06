// SPDX-License-Identifier: GPL-3.0-or-later
//! Regeneration on the tick (`SF2-RULES-A-REGEN`, `src: 0x00876d40`, `0x00876710` [decomp]).
//!
//! Health every 4 ticks, mana every 16. Both come to 5 x level per second for an NPC: health
//! `2 x R` per 0.4 s, mana `8 x R` per 1.6 s, with `R` the figure's level.

use crate::stats::{FigureClass, FigureStats};
use crate::world::Entity;

/// Ticks between two health regeneration steps.
pub const HEALTH_PERIOD: u64 = 4;
/// Ticks between two mana regeneration steps.
pub const MANA_PERIOD: u64 = 16;
/// The hero/avatar mana step as a share of maximum mana.
pub const HERO_MANA_SHARE: f32 = 0.025;
/// The NPC mana step per level.
pub const NPC_MANA_PER_LEVEL: f32 = 8.0;
/// The health step per level.
pub const HEALTH_PER_LEVEL: f32 = 2.0;

/// One health step: `2 x R x (1 + sum of the ability regeneration modifiers)`.
#[must_use]
pub fn health_delta(stats: &FigureStats) -> f32 {
    HEALTH_PER_LEVEL * f32::from(stats.level) * (1.0 + stats.health_regen_mod)
}

/// One mana step: `(R x 8 for an NPC; 0.025 x max mana for a hero or avatar) x (1 + ability
/// modifiers) x ManaRegenFactor`.
#[must_use]
pub fn mana_delta(stats: &FigureStats) -> f32 {
    let base = if stats.class == FigureClass::Hero {
        HERO_MANA_SHARE * stats.max_mana()
    } else {
        NPC_MANA_PER_LEVEL * f32::from(stats.level)
    };
    base * (1.0 + stats.mana_regen_mod) * stats.mana_regen_factor
}

/// Apply the regeneration due at `tick` (the tick being run) to every living figure with stats.
/// A figure does not regain health when it is full, while its block counter is set, or while it
/// is held back below its master's level; a dead figure regains nothing. Each pool is clamped
/// to its maximum by the change function.
pub fn step(entities: &mut [Entity], tick: u64) {
    let health_due = tick.is_multiple_of(HEALTH_PERIOD);
    let mana_due = tick.is_multiple_of(MANA_PERIOD);
    if !health_due && !mana_due {
        return;
    }
    for entity in entities.iter_mut().filter(|e| e.alive) {
        let Some(stats) = entity.stats.as_mut() else {
            continue;
        };
        if health_due
            && stats.is_alive()
            && stats.health < stats.max_health()
            && stats.regen_block == 0
            && !stats.regen_held
        {
            let delta = health_delta(stats);
            stats.change_health(delta);
        }
        if mana_due && stats.mana < stats.max_mana() {
            let delta = mana_delta(stats);
            stats.change_mana(delta);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn an_npc_regenerates_five_times_its_level_per_second_in_both_pools() {
        let s = FigureStats::from_values(100, 100, 0, 7, FigureClass::ClassTwo);
        // per second = 10 ticks.
        let health_per_s = health_delta(&s) * 10.0 / HEALTH_PERIOD as f32;
        let mana_per_s = mana_delta(&s) * 10.0 / MANA_PERIOD as f32;
        assert!((health_per_s - 35.0).abs() < 1e-4);
        assert!((mana_per_s - 35.0).abs() < 1e-4);
    }

    #[test]
    fn a_hero_regains_a_share_of_maximum_mana_and_modifiers_scale_both() {
        let mut hero = FigureStats::from_values(100, 400, 0, 3, FigureClass::Hero);
        assert!((mana_delta(&hero) - 10.0).abs() < 1e-5);
        hero.mana_regen_mod = 0.5;
        hero.mana_regen_factor = 0.5;
        assert!((mana_delta(&hero) - 7.5).abs() < 1e-5);
        hero.health_regen_mod = 0.25;
        assert!((health_delta(&hero) - 7.5).abs() < 1e-5);
    }
}

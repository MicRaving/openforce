// SPDX-License-Identifier: GPL-3.0-or-later
//! Small fixed differences between figures of one unit (ours, RENDER-06-FIGURES "One of many",
//! IMPROVE-C2): a shade a little lighter or darker, warmer or cooler, some wear, and a height a few
//! percent off. The engine draws every figure of a unit alike: one mesh, one texture, one scale
//! (`sql_unit` scaling through `CDrwObject` `+0x24`, 0x0086F940).
//!
//! Drawing only. The look is a number made from the figure's slot and unit, so it is the same in
//! every session and after every load; neither the sim nor its random stream is asked. One setting
//! ([`set_enabled`], `Graphic.FigureVariety`) switches it together with the second deaths and the
//! troll's gestures ([`crate::carried_clip`]), off by default.

use sf_game::figure::{KIND_AVATAR, KIND_HERO};
use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Switch the variety of figures (the settings' `Graphic.FigureVariety`).
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Whether the variety of figures is on.
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// The most a figure's size differs from its unit's, either way.
pub const GROW_LIMIT: f32 = 0.035;

/// One figure's fixed look.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FigureLook {
    /// The shader's word, 0 for a figure drawn as its unit is: brightness in bits 8..=10
    /// (1..=7, 4 the texture's own), warmth in bits 4..=7 (0..=14, 7 the texture's own), wear in
    /// bits 0..=3. Eleven bits: with the target tint below it the instance's number stays under
    /// 2^23, where a float still holds the shader's `+ 0.5`.
    pub bits: u16,
    /// The size's difference: the figure is drawn `1 + grow` times its unit's size.
    pub grow: f32,
}

/// The splitmix step: 32 well mixed bits from a seed of ours.
fn mixed(seed: u32) -> u32 {
    let mut z = seed.wrapping_add(0x9E37_79B9);
    z = (z ^ (z >> 16)).wrapping_mul(0x21F0_AAAD);
    z = (z ^ (z >> 15)).wrapping_mul(0x735A_2D97);
    z ^ (z >> 15)
}

/// The look of the figure in `slot` of unit `unit`.
pub fn look_of(slot: u16, unit: u16) -> FigureLook {
    let r = mixed(u32::from(slot) << 16 | u32::from(unit));
    let brightness = 1 + (r & 0xFF) % 7;
    let warmth = ((r >> 8) & 0xFF) % 15;
    let wear = (r >> 16) & 15;
    let size = (r >> 20) as f32 / 4095.0 * 2.0 - 1.0;
    FigureLook {
        bits: (brightness << 8 | warmth << 4 | wear) as u16,
        grow: size * GROW_LIMIT,
    }
}

/// The look `figure` in `slot` is drawn with when its body is made of `meshes`: none for a person
/// the game knows by name (an NPC id), a hero or the avatar; the size alone for a body that wears
/// its side's colour (the `_cold`/`_warm` meshes, [`crate::figure_colour`]), whose shade tells
/// whose it is.
pub fn look_for(slot: u16, figure: &sf_game::Figure, meshes: &[String]) -> FigureLook {
    let named = figure.npc_id != 0 || matches!(figure.job.task, KIND_HERO | KIND_AVATAR);
    let sided = meshes.iter().any(|m| {
        crate::figure_colour::SUFFIXES
            .iter()
            .any(|s| m.ends_with(s))
    });
    if named {
        return FigureLook::default();
    }
    let look = look_of(slot, figure.unit_id);
    FigureLook {
        bits: if sided { 0 } else { look.bits },
        ..look
    }
}

/// Which of `count` deaths the figure in `slot` dies: from the seeded pose the sim gave the corpse
/// at its death (FIG-JOB-14), which a save keeps, so a body lies the same after a load and the
/// next figure in the slot may fall another way.
pub fn death_of(slot: u16, corpse: Option<&sf_game::corpse::CorpsePose>, count: usize) -> u8 {
    let seed = corpse.map_or(0, |c| {
        (c.roll as u16 as u32) << 16 ^ (c.yaw as u16 as u32) << 4 ^ u32::from(c.fall)
    });
    let pick = mixed(seed ^ mixed(u32::from(slot))) as usize;
    u8::try_from(pick.checked_rem(count).unwrap_or(0)).unwrap_or(0)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use sf_game::Figure;

    #[test]
    fn a_look_is_fixed_small_and_spread() {
        let looks: Vec<FigureLook> = (1..=200).map(|slot| look_of(slot, 86)).collect();
        assert_eq!(looks[0], look_of(1, 86), "the same figure looks the same");
        for l in &looks {
            assert!((1..=7).contains(&(l.bits >> 8)));
            assert!((l.bits >> 4) & 15 <= 14);
            assert!(l.grow.abs() <= GROW_LIMIT);
            // The number beside the widest tint still holds the shader's half.
            let n = 4095.0 + 4096.0 * f32::from(l.bits);
            assert_eq!((n + 0.5) as u32, 4095 + 4096 * u32::from(l.bits));
        }
        let distinct: std::collections::BTreeSet<u16> = looks.iter().map(|l| l.bits).collect();
        assert!(distinct.len() > 150, "{} looks", distinct.len());
        assert!(looks.iter().any(|l| l.grow > 0.02) && looks.iter().any(|l| l.grow < -0.02));
    }

    #[test]
    fn persons_and_heroes_keep_the_units_look_and_side_colours_their_shade() {
        let goblin = ["figure_npc_goblin_green".to_string()];
        let plain = Figure::default();
        assert_ne!(look_for(5, &plain, &goblin), FigureLook::default());
        let named = Figure {
            npc_id: 1234,
            ..Figure::default()
        };
        assert_eq!(look_for(5, &named, &goblin), FigureLook::default());
        for task in [KIND_HERO, KIND_AVATAR] {
            let mut f = Figure::default();
            f.job.task = task;
            assert_eq!(look_for(5, &f, &goblin), FigureLook::default());
        }
        for suffix in crate::figure_colour::SUFFIXES {
            let sided = [format!("figure_orc_fighter{suffix}")];
            let look = look_for(5, &plain, &sided);
            assert_eq!(look.bits, 0, "the side's colour stays the side's");
            assert_eq!(look.grow, look_of(5, plain.unit_id).grow);
            assert_eq!(look_for(5, &named, &sided), FigureLook::default());
        }
    }

    #[test]
    fn both_deaths_are_died_and_one_is_enough_for_one() {
        let died: Vec<u8> = (0..64).map(|s| death_of(s, None, 2)).collect();
        assert!(died.contains(&0) && died.contains(&1));
        assert_eq!(death_of(3, None, 1), 0);
        assert_eq!(death_of(3, None, 0), 0);
    }
}

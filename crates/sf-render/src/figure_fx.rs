// SPDX-License-Identifier: GPL-3.0-or-later
//! Ice and fire bodies at Lighting Extreme (ours, owner 2026-12-09; RENDER-01-R39-icefire39-1..3).
//!
//! * **The ice golem** draws as mild SF2-style refractive glass ([`crate::refract`]): what lies
//!   behind it is seen through it, slightly tinted and blurred, over the figure's own painted
//!   texture. The ice elemental is *not* touched: the original already draws it additive.
//! * **The fire elemental and the lava golem** get an ember pulse: a flat emission
//!   ([`crate::scene::Material::emission`]) changed every frame through
//!   [`crate::gpu::GpuRenderer::apply_material_updates`]. The lava golem's emission is masked by
//!   the texel's brightness in the shader, so only the hot veins glow, not the grey rock.
//!
//! **Which figures** is a stem rule, ours: the original carries no flag for it (the golems' material
//! blocks equal the stone golem's: opaque, no self-illumination, same race and animset). A figure
//! stem is `figure_<...>`; its words name a body family (`golem`, `elemental`) and an element
//! (`ice`, `lava`, `fire`). Humanoids named for a school (`figure_npc_elf_*_ice`), the white-fur
//! animals and the dragons never name a family, so they stay as the original draws them.
//!
//! **Where it acts**: only with Lighting Extreme ([`crate::quality::extreme_lights`]); every other
//! level draws these figures exactly as before. The classification itself is data and always set
//! (it changes no pixel by itself).

use crate::refract::Refractive;

/// What a figure's material gets at Lighting Extreme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FigureFx {
    /// Nothing: every SF1 material but the three bodies below.
    #[default]
    None,
    /// The ice golem: refractive glass ([`ice_glass`]).
    IceGlass,
    /// A fire body: an ember pulse; `hot` masks the glow to the texel's bright parts (the lava
    /// golem's veins).
    Ember { hot: bool },
}

/// The figure fx a mesh stem and texture stem ask for ([`FigureFx`]'s stem rule).
pub fn of_names(mesh: Option<&str>, texture: Option<&str>) -> FigureFx {
    [mesh, texture]
        .into_iter()
        .flatten()
        .map(of_stem)
        .find(|fx| *fx != FigureFx::None)
        .unwrap_or_default()
}

fn of_stem(stem: &str) -> FigureFx {
    let lower = stem.to_ascii_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    if words.first() != Some(&"figure") {
        return FigureFx::None;
    }
    let has = |w: &str| words.contains(&w);
    match (has("golem"), has("elemental")) {
        (true, false) if has("ice") => FigureFx::IceGlass,
        (true, false) if has("lava") => FigureFx::Ember { hot: true },
        (false, true) if has("fire") => FigureFx::Ember { hot: false },
        _ => FigureFx::None,
    }
}

/// The glass of the ice golem. All numbers are ours (the original has no such material): a mild
/// preset, the figure's own painted texture still carries most of the picture.
pub const ICE_IOR: f32 = 1.10;
/// The reflectivity block (`r = 0.9 / 3`, the sky's share of the surface stays small).
pub const ICE_REFLECTIVITY: f32 = 0.9;
/// How much of the figure's texture lies over the glass (SF2's decal alpha stands for coverage;
/// the golem's texture is opaque, so this is the share instead).
pub const ICE_DECAL_WEIGHT: f32 = 0.62;
/// The tint of what is seen through the glass (a cold blue-white).
pub const ICE_TINT: [f32; 3] = [0.80, 0.92, 1.0];
/// How blurred what is seen through the glass is: the share of the copy's mip chain.
pub const ICE_BLUR: f32 = 0.10;

/// The refractive material parameters of the ice golem.
pub fn ice_glass() -> Refractive {
    Refractive::new(None, ICE_IOR, Some(ICE_REFLECTIVITY))
}

/// The ember's colour (a glowing orange, ours).
pub const EMBER_COLOUR: [f32; 3] = [1.0, 0.42, 0.10];
/// The pulse's slow period in seconds.
pub const EMBER_PERIOD: f32 = 2.4;
/// The flat emission's weakest and strongest strength on a body lit all over (the fire elemental).
pub const EMBER_BODY: [f32; 2] = [0.04, 0.24];
/// The same on a body whose veins only glow (the lava golem; masked by the texel in the shader).
pub const EMBER_VEINS: [f32; 2] = [0.10, 0.85];

/// The pulse `0..=1` at `seconds` for a body of `phase` (any real; a body's own offset keeps two
/// neighbours from breathing together): a slow swell with a faster flicker on it.
pub fn ember_level(seconds: f32, phase: f32) -> f32 {
    if !seconds.is_finite() || !phase.is_finite() {
        return 0.0;
    }
    let tau = std::f32::consts::TAU;
    let slow = 0.5 + 0.5 * (tau * (seconds / EMBER_PERIOD + phase)).sin();
    let fast = 0.5 + 0.5 * (tau * (seconds * 3.7 + phase * 2.3) + 1.3).sin();
    (0.75 * slow + 0.25 * fast).clamp(0.0, 1.0)
}

/// The flat emission colour for a pulse `level`.
pub fn ember_emission(level: f32, hot: bool) -> [f32; 3] {
    let [lo, hi] = if hot { EMBER_VEINS } else { EMBER_BODY };
    let s = lo + (hi - lo) * level.clamp(0.0, 1.0);
    EMBER_COLOUR.map(|c| c * s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stem_rule_picks_the_three_bodies() {
        assert_eq!(
            of_names(Some("figure_npc_golem_ice"), None),
            FigureFx::IceGlass
        );
        assert_eq!(
            of_names(Some("figure_npc_golem_lava"), Some("figure_npc_golem_lava")),
            FigureFx::Ember { hot: true }
        );
        assert_eq!(
            of_names(Some("Figure_NPC_Elemental_Fire"), None),
            FigureFx::Ember { hot: false }
        );
        // The texture's name is read too.
        assert_eq!(
            of_names(Some("part"), Some("figure_npc_golem_ice")),
            FigureFx::IceGlass
        );
    }

    #[test]
    fn everything_else_stays_as_the_original_draws_it() {
        for stem in [
            "figure_npc_elemental_ice",
            "figure_npc_elemental_air",
            "figure_npc_elemental_earth",
            "figure_npc_golem_stone",
            "figure_npc_smalldragon_fire",
            "figure_animal_bear_ice",
            "figure_animal_wolf_ice",
            "figure_npc_elf_male_ice",
            "figure_npc_darkelf_female_fire",
            "figure_orc_firemaster_a",
            "figure_boss_demon",
            "worlditem_spawn_elemental_fire",
            "effect_spell_iceblock01",
            "landscape_icefloe",
            "nature_golem_ice",
        ] {
            assert_eq!(of_names(Some(stem), Some(stem)), FigureFx::None, "{stem}");
        }
        assert_eq!(of_names(None, None), FigureFx::None);
    }

    /// The classifier against the shipped corpus: exactly the three bodies of the report, no
    /// other `figure_*` stem. Skips without the corpus.
    #[test]
    fn the_corpus_has_exactly_the_intended_figures() {
        let Some(root) = std::env::var_os("SPELLFORCE_CORPUS") else {
            return;
        };
        let dir = std::path::Path::new(&root).join("mesh");
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return;
        };
        let mut picked = std::collections::BTreeSet::new();
        let mut seen = 0usize;
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if !stem.to_ascii_lowercase().starts_with("figure_") {
                continue;
            }
            seen += 1;
            if of_names(Some(stem), None) != FigureFx::None {
                picked.insert(stem.to_ascii_lowercase());
            }
        }
        if seen == 0 {
            return;
        }
        let want: std::collections::BTreeSet<String> = [
            "figure_npc_golem_ice",
            "figure_npc_golem_lava",
            "figure_npc_elemental_fire",
        ]
        .map(String::from)
        .into();
        assert_eq!(picked, want, "of {seen} figure stems");
    }

    #[test]
    fn the_ember_oscillates_within_its_range() {
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        for i in 0..2000 {
            let level = ember_level(i as f32 * 0.01, 0.37);
            assert!((0.0..=1.0).contains(&level), "{level}");
            lo = lo.min(level);
            hi = hi.max(level);
            for hot in [false, true] {
                let [r, g, b] = ember_emission(level, hot);
                let [min, max] = if hot { EMBER_VEINS } else { EMBER_BODY };
                assert!(r >= EMBER_COLOUR[0] * min - 1e-6 && r <= EMBER_COLOUR[0] * max + 1e-6);
                assert!(g > 0.0 && b > 0.0);
            }
        }
        // It swings over most of its range, and two phases do not move together.
        assert!(lo < 0.15 && hi > 0.85, "{lo}..{hi}");
        assert!((ember_level(0.9, 0.0) - ember_level(0.9, 0.5)).abs() > 0.05);
        // Never NaN on a hostile clock.
        assert_eq!(ember_level(f32::NAN, 0.0), 0.0);
    }

    #[test]
    fn the_glass_is_mild() {
        let g = ice_glass();
        assert!(g.strength() > 0.0 && g.strength() <= 0.15);
        let [through, reflected] = g.weights();
        assert!(through > 0.6 && reflected < 0.15, "{through} {reflected}");
        const { assert!(ICE_DECAL_WEIGHT > 0.5 && ICE_DECAL_WEIGHT < 1.0) };
    }
}

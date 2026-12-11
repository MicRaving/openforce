// SPDX-License-Identifier: GPL-3.0-or-later
//! **Lit windows at night** (ours, lane xgi38, owner 2026-12-09; `docs/spec/RENDER-01.md`
//! RENDER-01-R38-xgi38-5). Lighting Extreme only.
//!
//! The original draws a building's windows as part of its texture, dark by day and by night.
//! Ours: a table of the window panes' boxes in the shipped building textures (our own reading
//! of the original atlases: every human building texture looked at on a 64-texel grid, each
//! glass pane boxed and classed as dark glass behind a lattice or coloured, leaded glass; the
//! boxes are in texels of the atlas at 1024 x 1024, whatever its stored size). Inside a box
//! the Extreme object shader decides texel by texel from the texture's own colour: dark glass
//! shows a warm room behind it (the lighter bars stay darker), coloured glass passes its own
//! colour (the dark leading stays dark). A share of the windows is lit, picked per building
//! patch and window ([`crate::xtune::K::WindowShare`]), and the glow follows the night
//! ([`crate::xtune::K::WindowGlow`] times the night's share). The bloom and the screen-space
//! bounce carry the glow onto the air and the ground round it.
//!
//! The idea (windows glowing at night) is the owner's, from a mod's screenshots; nothing of
//! that mod (its textures, apertures or numbers) is used.

/// The most windows one texture lists (the shader's fixed block per texture).
pub const PER_TEXTURE: usize = 16;
/// The side of the texel grid the boxes are given in.
pub const GRID: f32 = 1024.0;

/// One window pane's box in a building texture, texels of [`GRID`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub x0: u16,
    pub y0: u16,
    pub x1: u16,
    pub y1: u16,
    /// Coloured, leaded glass (it passes its own colour) rather than dark glass.
    pub stained: bool,
    /// Always lit (a brazier's coals), not one of the windows a share of which is lit.
    pub always: bool,
}

const fn w(x0: u16, y0: u16, x1: u16, y1: u16, stained: bool) -> Window {
    Window {
        x0,
        y0,
        x1,
        y1,
        stained,
        always: false,
    }
}

/// Glowing coals: coloured, always lit.
const fn e(x0: u16, y0: u16, x1: u16, y1: u16) -> Window {
    Window {
        x0,
        y0,
        x1,
        y1,
        stained: true,
        always: true,
    }
}

/// The building textures with windows and their panes (ours; see the module note).
pub const TABLE: &[(&str, &[Window])] = &[
    (
        "building_human_cattlebreeding_id1",
        &[w(598, 902, 676, 975, false), w(706, 902, 770, 975, false)],
    ),
    (
        "building_human_fisherhut_advanced_id1",
        &[w(722, 15, 818, 120, true), w(895, 42, 952, 118, false)],
    ),
    (
        "building_human_foodstore_id2",
        &[w(662, 138, 700, 185, false)],
    ),
    (
        "building_human_forge_id1",
        &[w(912, 850, 950, 925, false), w(964, 850, 1000, 925, false)],
    ),
    (
        "building_human_forge_steel_id1",
        &[
            w(168, 153, 220, 222, false),
            w(372, 153, 418, 262, false),
            w(558, 153, 608, 300, false),
            w(643, 153, 692, 300, false),
        ],
    ),
    (
        "building_human_grainfarm_id1",
        &[
            w(722, 845, 762, 905, false),
            w(768, 845, 800, 905, false),
            w(722, 950, 762, 1008, false),
            w(768, 950, 800, 1008, false),
            w(686, 534, 732, 586, true),
        ],
    ),
    (
        "building_human_huntinglodge_id2",
        &[w(422, 870, 480, 925, false)],
    ),
    (
        "building_human_main1_id1",
        &[
            w(62, 395, 138, 482, false),
            w(196, 395, 284, 482, false),
            w(596, 400, 654, 484, false),
            w(468, 422, 502, 458, true),
            w(884, 525, 958, 615, true),
            w(866, 795, 900, 855, true),
            w(930, 795, 972, 855, true),
        ],
    ),
    (
        "building_human_main1_id2",
        &[w(45, 905, 100, 1000, false), w(192, 938, 228, 985, true)],
    ),
    (
        "building_human_main2_id1",
        &[
            w(658, 175, 700, 332, true),
            w(708, 175, 760, 332, true),
            w(768, 175, 826, 332, true),
            w(836, 175, 906, 332, true),
            w(30, 428, 58, 490, false),
            w(104, 428, 134, 490, false),
            w(556, 458, 592, 510, false),
            w(618, 458, 652, 510, false),
            w(696, 458, 730, 510, false),
            w(762, 458, 796, 510, false),
            w(852, 458, 886, 510, false),
            w(914, 458, 946, 510, false),
        ],
    ),
    (
        "building_human_main2_id2",
        &[
            w(298, 620, 332, 690, false),
            w(400, 620, 434, 690, false),
            w(505, 620, 538, 690, false),
            w(598, 535, 688, 565, true),
            w(642, 808, 664, 850, false),
            w(710, 808, 736, 850, false),
            w(780, 808, 806, 850, false),
        ],
    ),
    (
        "building_human_main3_id1",
        &[
            w(806, 85, 846, 168, true),
            w(875, 85, 915, 168, true),
            w(943, 85, 985, 168, true),
            w(535, 262, 745, 298, false),
            w(785, 262, 1005, 298, false),
        ],
    ),
    (
        "building_human_main3_id2",
        &[
            w(200, 260, 410, 295, false),
            w(790, 260, 1005, 295, false),
            w(652, 388, 690, 445, false),
            w(710, 388, 748, 445, false),
            w(770, 388, 808, 445, false),
            w(834, 388, 868, 445, false),
            w(894, 388, 928, 445, false),
            w(950, 388, 988, 445, false),
        ],
    ),
    (
        "building_human_mine_id1",
        &[
            w(458, 632, 490, 672, true),
            w(585, 618, 638, 672, false),
            w(112, 912, 150, 985, false),
        ],
    ),
    (
        "building_human_sawmill_id2",
        &[
            w(115, 165, 206, 270, false),
            w(688, 680, 858, 756, false),
            w(706, 902, 845, 1015, false),
        ],
    ),
    (
        "building_human_shooting_range_id1",
        &[
            w(20, 440, 70, 510, false),
            w(106, 440, 158, 510, false),
            w(510, 668, 588, 742, false),
            w(686, 900, 732, 955, false),
            w(780, 900, 826, 955, false),
        ],
    ),
    (
        "building_human_siege_id1",
        &[w(240, 345, 320, 402, true), w(708, 345, 790, 402, true)],
    ),
    (
        "building_human_siege_id2",
        &[
            w(36, 598, 72, 685, true),
            w(108, 598, 152, 685, true),
            w(195, 598, 240, 685, true),
            w(285, 598, 330, 685, true),
            w(378, 598, 420, 685, true),
            w(465, 598, 505, 685, true),
            w(548, 598, 590, 685, true),
            w(628, 598, 668, 685, true),
        ],
    ),
    (
        "building_human_smeltingworks_id1",
        &[
            w(18, 742, 46, 772, false),
            w(84, 742, 112, 772, false),
            w(136, 742, 162, 772, false),
            w(358, 745, 386, 772, false),
            w(440, 745, 468, 772, false),
            w(848, 808, 868, 844, false),
            w(902, 808, 922, 844, false),
            w(958, 808, 978, 844, false),
            w(848, 960, 868, 990, false),
            w(902, 960, 922, 990, false),
            w(958, 960, 978, 990, false),
        ],
    ),
    // The white-magic tower's four braziers: their coals glow as coloured glass does.
    (
        "building_human_tower_whitemagic_id1",
        &[
            e(905, 455, 987, 533),
            e(905, 551, 987, 637),
            e(905, 661, 987, 743),
            e(905, 775, 987, 857),
        ],
    ),
    (
        "building_human_wall_tower_id1",
        &[w(38, 180, 118, 250, false)],
    ),
    // The other races (lane xgi38, owner 2026-12-09): the same reading of the shipped atlases;
    // `e` = always lit (coals, lava, a lantern's panes).
    (
        "building_darkelf_headquarter_large_id2",
        &[
            w(295, 15, 372, 112, true),
            w(438, 15, 508, 112, true),
            w(295, 158, 372, 250, true),
            w(438, 158, 508, 250, true),
        ],
    ),
    (
        "building_darkelf_headquarter_medium_id1",
        &[
            w(235, 430, 375, 585, true),
            w(640, 380, 775, 520, true),
            w(235, 660, 375, 815, true),
        ],
    ),
    (
        "building_darkelf_headquarter_small_id2",
        &[w(525, 65, 720, 250, true)],
    ),
    ("building_darkelf_lantern", &[e(60, 520, 330, 940)]),
    (
        "building_darkelf_mine_mithril_id2",
        &[w(38, 815, 100, 880, true), w(68, 935, 125, 990, true)],
    ),
    (
        "building_darkelf_onyxshrine_id1",
        &[w(845, 30, 985, 170, true)],
    ),
    (
        "building_darkelf_onyxtower_id1",
        &[w(800, 45, 995, 225, true), w(740, 530, 1010, 730, true)],
    ),
    (
        "building_darkelf_tower_blackmagic_id1",
        &[e(490, 225, 760, 390)],
    ),
    (
        "building_darkelf_wall_towngate_id1",
        &[e(455, 405, 680, 535)],
    ),
    (
        "building_darkelf_wall_towngate_id2",
        &[e(490, 225, 760, 390)],
    ),
    ("building_dwarf_forge", &[e(25, 412, 48, 440)]),
    (
        "building_dwarf_lantern",
        &[
            e(140, 400, 390, 890),
            e(690, 15, 845, 145),
            e(780, 780, 995, 1005),
        ],
    ),
    ("building_dwarf_smeltingworks_id2", &[e(92, 275, 150, 312)]),
    (
        "building_dwarf_truesilver_forge_id3",
        &[w(90, 690, 320, 920, true)],
    ),
    (
        "building_elf_foodstore_id1",
        &[w(882, 92, 938, 148, true), w(886, 294, 938, 344, true)],
    ),
    (
        "building_elf_headquarter_large_id2",
        &[
            w(24, 352, 60, 430, false),
            w(104, 352, 144, 430, false),
            w(184, 352, 226, 430, false),
            w(264, 352, 306, 430, false),
            w(342, 352, 384, 430, false),
            w(426, 352, 468, 430, false),
            w(520, 352, 560, 430, false),
            w(596, 352, 636, 430, false),
        ],
    ),
    (
        "building_elf_huntinglodge_advanced_id2",
        &[
            w(490, 68, 530, 130, true),
            w(512, 228, 562, 296, true),
            w(266, 360, 320, 428, true),
            w(106, 566, 158, 636, true),
            w(498, 574, 554, 650, true),
            w(896, 360, 960, 428, true),
        ],
    ),
    ("building_elf_lenyagatherer_id2", &[e(410, 660, 580, 800)]),
    (
        "building_elf_main1_id1",
        &[
            w(328, 268, 376, 420, true),
            w(468, 268, 516, 420, true),
            w(608, 268, 656, 420, true),
            w(748, 268, 796, 420, true),
        ],
    ),
    (
        "building_elf_woodcutterhut_id1",
        &[w(630, 455, 664, 590, false), w(688, 455, 722, 590, false)],
    ),
    (
        "building_orc_bloodshrine",
        &[
            e(893, 28, 927, 48),
            e(525, 450, 565, 468),
            e(785, 425, 820, 444),
            e(645, 772, 685, 790),
            e(738, 782, 775, 802),
            e(872, 772, 915, 790),
        ],
    ),
    ("building_orc_smeltingworks_id1", &[e(936, 210, 1000, 278)]),
];

/// Materials uploaded with and without a window slot since the process started (the probe
/// `render.xlight.windows`): `(with, all)`.
static MATERIALS: [std::sync::atomic::AtomicU32; 2] = [
    std::sync::atomic::AtomicU32::new(0),
    std::sync::atomic::AtomicU32::new(0),
];

/// Count one uploaded material (see [`materials`]).
pub fn count_material(windowed: bool) {
    use std::sync::atomic::Ordering;
    if windowed {
        MATERIALS[0].fetch_add(1, Ordering::Relaxed);
    }
    MATERIALS[1].fetch_add(1, Ordering::Relaxed);
}

/// `(materials with a window slot, all materials)` uploaded so far.
pub fn materials() -> (u32, u32) {
    use std::sync::atomic::Ordering;
    (
        MATERIALS[0].load(Ordering::Relaxed),
        MATERIALS[1].load(Ordering::Relaxed),
    )
}

/// A texture name's stem in lower case (`texture\Building_Human_Main1_ID1.dds` ->
/// `building_human_main1_id1`).
fn stem(name: &str) -> String {
    let base = name.rsplit(['\\', '/']).next().unwrap_or(name);
    let base = base
        .rsplit_once('.')
        .map_or(base, |(stem, _)| stem)
        .to_ascii_lowercase();
    base
}

/// A texture's slot in the table, 1-based (0: no windows), as the material uniform carries it.
pub fn slot_of(texture_name: &str) -> f32 {
    let stem = stem(texture_name);
    TABLE
        .iter()
        .position(|(name, _)| *name == stem)
        .map_or(0.0, |i| (i + 1) as f32)
}

/// The table as the Extreme shader reads it: [`PER_TEXTURE`] boxes per texture in uv,
/// `(u0, v0, u1, v1)`, `u1` raised by 2 for coloured glass, `v1` by 2 for always lit, a zero
/// box ending a list.
pub fn gpu_table() -> Vec<[f32; 4]> {
    let mut out = vec![[0.0; 4]; TABLE.len() * PER_TEXTURE];
    for (t, (_, windows)) in TABLE.iter().enumerate() {
        for (i, win) in windows.iter().take(PER_TEXTURE).enumerate() {
            if let Some(slot) = out.get_mut(t * PER_TEXTURE + i) {
                let u1 = f32::from(win.x1) / GRID + if win.stained { 2.0 } else { 0.0 };
                let v1 = f32::from(win.y1) / GRID + if win.always { 2.0 } else { 0.0 };
                *slot = [f32::from(win.x0) / GRID, f32::from(win.y0) / GRID, u1, v1];
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]
    use super::*;

    /// Every box is inside the grid, not empty, and a texture lists no more than the shader's
    /// block; every texture is listed once.
    #[test]
    fn every_window_box_is_inside_its_atlas_and_fits_the_block() {
        let mut names = std::collections::BTreeSet::new();
        for (name, windows) in TABLE {
            assert!(names.insert(*name), "{name} twice");
            assert!(
                !windows.is_empty() && windows.len() <= PER_TEXTURE,
                "{name}"
            );
            for w in *windows {
                assert!(w.x0 < w.x1 && w.y0 < w.y1, "{name} {w:?}");
                assert!(
                    f32::from(w.x1) <= GRID && f32::from(w.y1) <= GRID,
                    "{name} {w:?}"
                );
            }
        }
    }

    /// The slot follows the name however the path and case are written; the GPU table ends each
    /// list with a zero box and marks the coloured glass.
    #[test]
    fn a_texture_finds_its_slot_and_the_table_marks_its_glass() {
        assert_eq!(slot_of("texture\\Building_Human_Main1_ID1.dds"), 8.0);
        assert_eq!(slot_of("building_human_main1_id1"), 8.0);
        assert_eq!(slot_of("building_human_frame_id1.dds"), 0.0);
        let table = gpu_table();
        assert_eq!(table.len(), TABLE.len() * PER_TEXTURE);
        let main1 = &table[7 * PER_TEXTURE..8 * PER_TEXTURE];
        assert!(main1[0][2] < 1.0, "dark glass");
        assert!(main1[3][2] > 2.0, "coloured glass");
        assert_eq!(main1[7], [0.0; 4]);
    }
}

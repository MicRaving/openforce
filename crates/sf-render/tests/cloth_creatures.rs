// SPDX-License-Identifier: GPL-3.0-or-later
//! Which figures get cloth (RENDER-10-A, r44 figanim) over the real install: the creatures'
//! free `BoneNN` chains are body, not capes, so a spider, a beetle and a troll hurler get none
//! (their legs were simulated as cloth and fell off the figure); the hero's robe and cape keep
//! theirs. Skips without `SPELLFORCE_INSTALL`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_render::{Art, FigureModel, HeroLook};
use std::path::PathBuf;

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

fn particles(art: &Art, figure: &sf_game::Figure) -> Option<usize> {
    let recipe = art.dress(figure, HeroLook::default())?;
    let model = FigureModel::load(art, &recipe).ok()?;
    // A humanoid without cloth has a body-only source (no particles, RENDER-10-J): not cloth.
    model
        .cloth_source()
        .map(|c| c.particles.len())
        .filter(|n| *n > 0)
}

fn unit(id: u16) -> sf_game::Figure {
    sf_game::Figure {
        unit_id: id,
        ..sf_game::Figure::default()
    }
}

#[test]
fn creatures_have_no_cloth_and_the_heros_robe_keeps_it() {
    let Some(art) = art() else { return };
    // 200 giant spider, 208 giant beetle, 319 basilisk, 447 troll hurler.
    for id in [200u16, 208, 319, 447] {
        assert_eq!(particles(&art, &unit(id)), None, "unit {id} got cloth");
    }
    // The avatar in a robe (item 578) keeps its skirt.
    let mut equipment = [0u16; 16];
    equipment[2] = 578;
    let avatar = sf_game::Figure {
        owner: 1,
        equipment,
        ..sf_game::Figure::default()
    };
    // (r67: 43 since the knee patches under the hem stay skinned, RENDER-10-H; 60 before.)
    assert!(particles(&art, &avatar).is_some_and(|n| n >= 30));
}

#[test]
fn the_slit_robes_leg_and_soles_are_not_cloth() {
    let Some(art) = art() else { return };
    // Tahira's robe (item 3264, the prologue avatar, female; `Screenshots/cloth_glitch.png`):
    // the slit shows her calf and the robe mesh carries her shoes. Before r67 the shoes' soles
    // (bind z -0.011, weighted to the foot bones) and the calf patches were skirt particles,
    // 68 in all, and pulled skin-coloured slivers past the feet; the skirt's own sheet is ~44.
    let mut equipment = [0u16; 16];
    equipment[2] = 3264;
    let tahira = sf_game::Figure {
        owner: 1,
        equipment,
        ..sf_game::Figure::default()
    };
    let recipe = art
        .dress(
            &tahira,
            HeroLook {
                head: 1,
                female: true,
            },
        )
        .unwrap();
    let model = FigureModel::load(&art, &recipe).unwrap();
    let cloth = model.cloth_source().expect("the robe keeps its skirt");
    let n = cloth.particles.len();
    assert!((30..=50).contains(&n), "{n} particles");
    let lowest = cloth
        .verts
        .iter()
        .map(|v| model.mesh.vertices[v[0] as usize].position[2])
        .fold(f32::MAX, f32::min);
    assert!(lowest > 0.0, "a sole is cloth (bind z {lowest})");
}

#[test]
fn the_robes_boots_and_legs_are_not_cloth() {
    let Some(art) = art() else { return };
    // The robe mesh carries the legs and boots under the hem; with them as skirt particles the
    // owner's hero lost its feet and the lower robe turned pale (r46: 116 particles for item 578).
    // The skirt alone is about 60.
    for item in [573u16, 578] {
        let mut equipment = [0u16; 16];
        equipment[2] = item;
        let avatar = sf_game::Figure {
            owner: 1,
            equipment,
            ..sf_game::Figure::default()
        };
        let n = particles(&art, &avatar).unwrap_or(0);
        assert!(
            (30..=75).contains(&n),
            "robe {item}: {n} particles (legs or boots simulated as cloth, or no skirt)"
        );
    }
}

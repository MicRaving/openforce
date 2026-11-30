// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the feet of the Greyfell figures stand: the lowest posed vertex per clip, relative to
//! the node origin (the ground). `foot_audit [map]`; a tool, not a gate.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::{Art, ClipKind, FigureModel, HeroLook};
use std::path::PathBuf;

fn main() {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
    let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").unwrap());
    let map_path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| corpus.join("map/campaign/000_Greyfell.map"));
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let mut world = sf_render::world_from_map_file(&map_path).unwrap();
    let doc = sf_map::MapDocument::load(&map_path).unwrap();
    let catalog = sf_game::units::UnitCatalog::from_database(&db);
    world.populate_from_map(&doc, &catalog);
    let mut seen = std::collections::BTreeSet::new();
    for (_, figure) in world.figures().filter(|(_, f)| !f.is_free()) {
        let Some(recipe) = art.dress(figure, HeroLook::default()) else {
            continue;
        };
        if !seen.insert(recipe.meshes.join("+")) {
            continue;
        }
        let Ok(model) = FigureModel::load(&art, &recipe) else {
            continue;
        };
        let mut line = format!("unit {:5} {:48}", figure.unit_id, recipe.meshes[0]);
        for kind in [
            None,
            Some(ClipKind::Idle),
            Some(ClipKind::Walk),
            Some(ClipKind::Attack),
        ] {
            let mut lo = f32::MAX;
            let mut hi = f32::MIN;
            let duration = kind
                .and_then(|k| model.clip(k))
                .map_or(0.0, |(_, a)| a.duration);
            let steps = if kind.is_some() { 8 } else { 1 };
            for i in 0..steps {
                let t = duration * i as f32 / steps as f32;
                for v in model.pose(kind, t, 0.0) {
                    lo = lo.min(v.position[1]);
                    hi = hi.max(v.position[1]);
                }
            }
            line += &format!(" {:?}: {lo:+.3}..{hi:.2}", kind.map(|k| format!("{k:?}")));
        }
        println!("{line}");
    }
}

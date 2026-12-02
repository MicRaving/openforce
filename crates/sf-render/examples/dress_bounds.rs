// SPDX-License-Identifier: GPL-3.0-or-later
//! A headless sweep over every item an avatar slot accepts (`ItemCatalog::equip_slot_accepts`)
//! and over the whole-body items (sub-category 11): each is worn by the male and the female
//! avatar, posed (idle, walk, attack), and its posed bounds are compared with the naked
//! avatar's. Prints one row per outlier. A tool, not a gate.
//!
//! `dress_bounds [--all]` with `SPELLFORCE_INSTALL` and `SPELLFORCE_CORPUS` set.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::items::ItemCatalog;
use sf_game::Figure;
use sf_render::{Art, ClipKind, FigureModel, HeroLook};
use std::path::PathBuf;

#[derive(Clone, Copy)]
struct Bounds {
    min: [f32; 3],
    max: [f32; 3],
}

fn bounds(model: &FigureModel, kind: ClipKind, frac: f32) -> Option<Bounds> {
    let dur = model
        .clip(kind)
        .map_or(0.0, |(k, a)| if k == kind { a.duration } else { 0.0 });
    let v = model.pose(Some(kind), dur * frac, 0.0);
    let mut b = Bounds {
        min: [f32::MAX; 3],
        max: [f32::MIN; 3],
    };
    for vertex in &v {
        for a in 0..3 {
            b.min[a] = b.min[a].min(vertex.position[a]);
            b.max[a] = b.max[a].max(vertex.position[a]);
        }
    }
    (!v.is_empty()).then_some(b)
}

const POSES: [(ClipKind, f32); 3] = [
    (ClipKind::Idle, 0.0),
    (ClipKind::Walk, 0.3),
    (ClipKind::Attack, 0.45),
];

fn main() {
    let all = std::env::args().any(|a| a == "--all");
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").expect("install"));
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let catalog = ItemCatalog::from_database(&db);

    // `ITEMS=3310,3338`: print the per-pose boxes of these items (and of the naked figure).
    if let Ok(list) = std::env::var("ITEMS") {
        for female in [false, true] {
            for item in std::iter::once(0).chain(list.split(',').filter_map(|v| v.parse().ok())) {
                let mut equipment = [0u16; 16];
                equipment[2] = item;
                let figure = Figure {
                    owner: 1,
                    equipment,
                    ..Figure::default()
                };
                let recipe = art.dress(&figure, HeroLook { head: 1, female }).unwrap();
                let model = FigureModel::load(&art, &recipe).unwrap();
                for (k, f) in POSES {
                    let b = bounds(&model, k, f).unwrap();
                    println!(
                        "item {item} female={female} {k:?} min {:.2?} max {:.2?} {:?} {}",
                        b.min, b.max, recipe.meshes, recipe.animset
                    );
                }
            }
        }
        return;
    }
    let mut count = 0u32;
    let mut outliers = 0u32;
    for female in [false, true] {
        let look = HeroLook { head: 1, female };
        let figure = |equipment: [u16; 16]| Figure {
            owner: 1,
            unit_id: 0,
            equipment,
            ..Figure::default()
        };
        let naked_recipe = art.dress(&figure([0; 16]), look).unwrap();
        let naked = FigureModel::load(&art, &naked_recipe).unwrap();
        let base: Vec<Bounds> = POSES
            .iter()
            .map(|(k, f)| bounds(&naked, *k, *f).unwrap())
            .collect();
        println!(
            "naked female={female} idle min {:?} max {:?}",
            base[0].min, base[0].max
        );
        for item in 1..=u16::MAX {
            let Some(row) = catalog.row(item) else {
                continue;
            };
            let slot = (0u8..7)
                .find(|s| catalog.equip_slot_accepts(item, *s))
                .map(usize::from);
            let whole_body = row.kind == 1 && row.kind2 == 11;
            let slot = match slot {
                Some(s) => s,
                None if whole_body => 2,
                None => continue,
            };
            // Rings draw nothing; weapons and shields reach out of the body by design.
            if matches!(slot, 4 | 6) {
                continue;
            }
            let mut equipment = [0u16; 16];
            equipment[slot] = item;
            let Some(recipe) = art.dress(&figure(equipment), look) else {
                continue;
            };
            let Ok(model) = FigureModel::load(&art, &recipe) else {
                println!("slot {slot} item {item} female={female}: no model {recipe:?}");
                continue;
            };
            count += 1;
            // How far the posed figure leaves the naked figure's box, per direction.
            let mut below = 0.0f32;
            let mut above = 0.0f32;
            let mut side = 0.0f32;
            for ((k, f), b) in POSES.iter().zip(&base) {
                let Some(p) = bounds(&model, *k, *f) else {
                    continue;
                };
                below = below.max(b.min[1] - p.min[1]);
                above = above.max(p.max[1] - b.max[1]);
                for a in [0, 2] {
                    side = side.max(b.min[a] - p.min[a]).max(p.max[a] - b.max[a]);
                }
            }
            let held = matches!(slot, 1 | 3);
            let bad = !held && (below > 0.15 || above > 0.45 || side > 0.45);
            if bad {
                outliers += 1;
            }
            if bad || all || (whole_body && item == 2644) {
                println!(
                    "{}slot {slot} item {item} sub {} female={female}: below {below:.2} above \
                     {above:.2} side {side:.2} meshes {:?} animset {} attach {:?}",
                    if bad { "OUTLIER " } else { "" },
                    row.kind2,
                    recipe.meshes,
                    recipe.animset,
                    recipe
                        .attachments
                        .iter()
                        .map(|a| a.mesh.as_str())
                        .collect::<Vec<_>>(),
                );
            }
        }
    }
    println!("swept {count} dressings, {outliers} outliers");
}

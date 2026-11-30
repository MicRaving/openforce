// SPDX-License-Identifier: GPL-3.0-or-later
//! The avatar in every chest and legs item, male and female: does the dressed figure reach the
//! ground like the naked one (rest pose and walk)? A tool, not a gate. `SPELLFORCE_INSTALL`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_render::{Art, FigureModel, HeroLook};
use std::path::PathBuf;

fn low(v: &[sf_render::Vertex]) -> f32 {
    v.iter()
        .map(|p| p.position[1])
        .filter(|y| y.is_finite())
        .fold(f32::MAX, f32::min)
}
fn high(v: &[sf_render::Vertex]) -> f32 {
    v.iter()
        .map(|p| p.position[1])
        .filter(|y| y.is_finite())
        .fold(f32::MIN, f32::max)
}

fn main() {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    for female in [false, true] {
        let look = HeroLook {
            female,
            ..HeroLook::default()
        };
        let naked = sf_game::Figure {
            owner: 1,
            unit_id: 0,
            ..sf_game::Figure::default()
        };
        let model = FigureModel::load(&art, &art.dress(&naked, look).unwrap()).unwrap();
        let pose = model.pose(None, 0.0, 0.0);
        let (nlo, nhi) = (low(&pose), high(&pose));
        println!("female={female}: naked low {nlo:.3} high {nhi:.3}");
        let mesh_of = |slot: usize, item: u16| -> Option<Vec<String>> {
            let mut equipment = [0u16; 16];
            equipment[slot] = item;
            let fig = sf_game::Figure {
                owner: 1,
                unit_id: 0,
                equipment,
                ..sf_game::Figure::default()
            };
            let r = art.dress(&fig, look)?;
            r.meshes
                .iter()
                .any(|m| m.starts_with("figure_hero"))
                .then_some(r.meshes)
        };
        let mut chests: std::collections::BTreeMap<String, u16> = Default::default();
        let mut legss: std::collections::BTreeMap<String, u16> = Default::default();
        for item in 1..4000u16 {
            if let Some(m) = mesh_of(2, item) {
                if m.iter()
                    .any(|x| x.contains("_chest_") || x.contains("_robe_"))
                {
                    chests.entry(m.join("+")).or_insert(item);
                }
            }
            if let Some(m) = mesh_of(5, item) {
                if m.iter().any(|x| x.contains("_legs_")) {
                    legss.entry(m.join("+")).or_insert(item);
                }
            }
        }
        println!("chests {} legs {}", chests.len(), legss.len());
        let mut chest_opts: Vec<u16> = chests.values().copied().collect();
        let mut legs_opts: Vec<u16> = legss.values().copied().collect();
        chest_opts.push(0);
        legs_opts.push(0);
        let mut bad = 0;
        for &c in &chest_opts {
            for &l in &legs_opts {
                let mut equipment = [0u16; 16];
                equipment[2] = c;
                equipment[5] = l;
                let fig = sf_game::Figure {
                    owner: 1,
                    unit_id: 0,
                    equipment,
                    ..sf_game::Figure::default()
                };
                let Some(recipe) = art.dress(&fig, look) else {
                    continue;
                };
                if recipe
                    .meshes
                    .iter()
                    .any(|m| m.contains("_legs_") || m.contains("_robe_"))
                {
                    continue;
                }
                println!("NOLEGS chest {c} legs {l}: {:?}", recipe.meshes);
                let Ok(model) = FigureModel::load(&art, &recipe) else {
                    println!("chest {c} legs {l}: LOAD FAILED {:?}", recipe.meshes);
                    continue;
                };
                let rest = model.pose(None, 0.0, 0.0);
                let mut worst = low(&rest);
                for kind in model.clip_kinds().into_iter().filter(|k| {
                    let s = format!("{k:?}");
                    s.starts_with("Walk") || s.starts_with("War") || s.starts_with("Run")
                }) {
                    let dur = model.clip_duration(kind).unwrap_or(1.0).max(0.1);
                    for i in 0..8 {
                        worst = worst.max(low(&model.pose(Some(kind), dur * i as f32 / 8.0, 0.0)));
                    }
                }
                let rise = (worst - nlo) / (nhi - nlo);
                if rise > 0.05 {
                    bad += 1;
                    if bad < 40 {
                        println!("chest {c} legs {l}: rise {rise:.2} {:?}", recipe.meshes);
                    }
                }
            }
        }
        println!("bad combos {bad}");
    }
}

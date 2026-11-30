// SPDX-License-Identifier: GPL-3.0-or-later
//! Which figures lose their legs: every unit of the install, dressed, posed in rest, walk and
//! fight clips; flags a recipe with a body but no legs part, and a posed figure whose lowest
//! point rises well above its rest pose's (the legs gone or folded away). A tool, not a gate.
//! `SPELLFORCE_INSTALL`, optional `UNITS=1,2,3`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_render::{Art, FigureModel, HeroLook};
use std::path::PathBuf;

fn low_high(v: &[sf_render::Vertex]) -> (f32, f32) {
    let mut lo = f32::MAX;
    let mut hi = f32::MIN;
    for p in v {
        if p.position[1].is_finite() {
            lo = lo.min(p.position[1]);
            hi = hi.max(p.position[1]);
        }
    }
    (lo, hi)
}

fn main() {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let want: Vec<u16> = std::env::var("UNITS")
        .ok()
        .map(|v| v.split(',').filter_map(|n| n.trim().parse().ok()).collect())
        .unwrap_or_else(|| (1..2000).collect());
    for unit in want {
        let figure = sf_game::Figure {
            owner: 0,
            unit_id: unit,
            ..sf_game::Figure::default()
        };
        let Some(recipe) = art.dress(&figure, HeroLook::default()) else {
            continue;
        };
        let has_chest = recipe.meshes.iter().any(|m| m.contains("_chest_"));
        let has_legs = recipe.meshes.iter().any(|m| m.contains("_legs_"));
        let Ok(model) = FigureModel::load(&art, &recipe) else {
            println!("unit {unit}: LOAD FAILED {:?}", recipe.meshes);
            continue;
        };
        let rest = model.pose(None, 0.0, 0.0);
        let (rlo, rhi) = low_high(&rest);
        let mut worst = (0.0f32, String::new());
        for kind in model.clip_kinds().into_iter().filter(|k| {
            let s = format!("{k:?}");
            s.starts_with("Walk")
                || s.starts_with("War")
                || s.starts_with("Idle")
                || s.starts_with("Run")
        }) {
            let dur = model.clip_duration(kind).unwrap_or(1.0).max(0.1);
            for i in 0..8 {
                let v = model.pose(Some(kind), dur * i as f32 / 8.0, 0.0);
                let (lo, _) = low_high(&v);
                let rise = (lo - rlo) / (rhi - rlo).max(0.01);
                if rise.abs() > worst.0.abs() {
                    worst = (rise, format!("{kind:?}@{i}/8"));
                }
            }
        }
        let flag = (has_chest && !has_legs) || worst.0.abs() > 0.25;
        if flag || std::env::var_os("ALL").is_some() {
            println!(
                "unit {unit}: {}{} meshes {:?} worst low shift {:.2} at {}",
                if flag { "FLAG " } else { "" },
                if has_chest && !has_legs {
                    "chest-no-legs "
                } else {
                    ""
                },
                recipe.meshes,
                worst.0,
                worst.1
            );
        }
    }
}

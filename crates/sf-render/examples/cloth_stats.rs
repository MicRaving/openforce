// SPDX-License-Identifier: GPL-3.0-or-later
//! The cloth a model gets: particles, links, vertices and capsules. `cloth_stats` with
//! `SPELLFORCE_INSTALL`; `ITEMS=573,578` robes of the avatar (chest slot), `UNITS=1377` units.
//! A tool, not a gate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_render::{Art, FigureModel, HeroLook};
use std::path::PathBuf;

fn list(name: &str) -> Vec<u16> {
    std::env::var(name)
        .ok()
        .map(|v| v.split(',').filter_map(|n| n.trim().parse().ok()).collect())
        .unwrap_or_default()
}

fn show(art: &Art, label: &str, figure: &sf_game::Figure) {
    let Some(recipe) = art.dress(figure, HeroLook::default()) else {
        println!("{label}: no recipe");
        return;
    };
    let mut recipe = recipe;
    if std::env::var_os("GEAR").is_some() {
        // The two-handed sword and the Lemurian shield on whatever the figure wears.
        let mut equipment = [0u16; 16];
        equipment[1] = 2341;
        equipment[3] = 701;
        let gear = sf_game::Figure {
            owner: 1,
            equipment,
            ..sf_game::Figure::default()
        };
        if let Some(r) = art.dress(&gear, HeroLook::default()) {
            println!("gear: {:?}", r.attachments);
            recipe.attachments.extend(r.attachments);
        }
    }
    let model = FigureModel::load(art, &recipe).unwrap();
    match model.cloth_source() {
        None => println!("{label}: no cloth ({})", recipe.meshes.join("+")),
        Some(c) => {
            let (p, l, v, k) = c.counts();
            let pins = c.particles.iter().filter(|p| p.pin > 0.95).count();
            let free = c.particles.iter().filter(|p| p.pin < 0.05).count();
            println!(
                "{label}: {p} particles ({pins} pinned, {free} free), {l} links, {v} vertices, {k} capsules ({} body, rest weapon/shield); mean radii {:?}",
                c.body_capsules,
                c.capsules
                    .iter()
                    .map(|c| {
                        let mean = c.radii.iter().sum::<f32>() / c.radii.len() as f32;
                        (mean * 1000.0).round() / 1000.0
                    })
                    .collect::<Vec<_>>()
            );
        }
    }
}

fn main() {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    for item in list("ITEMS") {
        let mut equipment = [0u16; 16];
        equipment[2] = item;
        let avatar = sf_game::Figure {
            owner: 1,
            unit_id: 0,
            equipment,
            ..sf_game::Figure::default()
        };
        show(&art, &format!("item {item}"), &avatar);
    }
    for item in list("LEGS") {
        let mut equipment = [0u16; 16];
        equipment[5] = item;
        let avatar = sf_game::Figure {
            owner: 1,
            unit_id: 0,
            equipment,
            ..sf_game::Figure::default()
        };
        show(&art, &format!("legs item {item}"), &avatar);
    }
    for unit in list("UNITS") {
        let figure = sf_game::Figure {
            owner: 0,
            unit_id: unit,
            ..sf_game::Figure::default()
        };
        show(&art, &format!("unit {unit}"), &figure);
    }
}

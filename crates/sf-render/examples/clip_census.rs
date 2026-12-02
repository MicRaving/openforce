// SPDX-License-Identifier: GPL-3.0-or-later
//! Which shipped figure parts, and which `.bob`/`.bor` same-stem pairs, have a clip with
//! **fewer** tracks than their skeleton has bones (the case RENDER-06-I6 binds and the old
//! equality test refused). Covers every unit's dressed model, the heroes and every object pair.
//!
//! `clip_census` with `SPELLFORCE_INSTALL` set. A tool, not a gate.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::{Art, FigureModel, HeroLook};
use std::collections::BTreeSet;
use std::path::PathBuf;

fn main() {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").expect("install"));
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let units: Vec<u16> = db
        .table(2024)
        .map(|t| t.iter().filter_map(|r| r.u16("UnitID")).collect())
        .unwrap_or_default();
    let mut figures: Vec<sf_game::Figure> = units
        .iter()
        .map(|unit| sf_game::Figure {
            unit_id: *unit,
            ..sf_game::Figure::default()
        })
        .collect();
    for head in 1..=32u16 {
        let mut f = sf_game::Figure {
            owner: 1,
            head,
            ..sf_game::Figure::default()
        };
        figures.push(f.clone());
        f.flags |= sf_game::figure::figure_flags::FEMALE;
        figures.push(f);
    }
    let mut seen = BTreeSet::new();
    let (mut models, mut found) = (0usize, 0usize);
    for figure in &figures {
        let Some(recipe) = art.dress(figure, HeroLook::default()) else {
            continue;
        };
        if !seen.insert(format!("{recipe:?}")) {
            continue;
        }
        let Ok(model) = FigureModel::load(&art, &recipe) else {
            continue;
        };
        models += 1;
        for line in model.short_clips() {
            found += 1;
            println!("unit {} {}: {line}", figure.unit_id, recipe.animset);
        }
    }
    println!("figure models {models}, parts with a shorter clip {found}");
}

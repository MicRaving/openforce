// SPDX-License-Identifier: GPL-3.0-or-later
//! The unit-scale audit (scale-r46): for the units named in `UNITS` (comma separated ids,
//! `ALL` for the unit table), what the data says and what the renderer draws:
//!
//! * the creature row's `Scaling` — the figure record's scale word (`+0x205`), which the
//!   engine clamps to [50, 200] percent and divides by 100 (`0x007DA4B0`) to scale the body;
//! * the unit's worn items with their own `race`/`animset`/mesh (`sql_item.lua`), each item's
//!   registered reference scale (its race's `equipmentscaling`, `sql_race.lua`; a race-0 item
//!   registers none and draws at 1.0), and the factor the item's mesh draws at relative to the
//!   body (`body_reference / item_reference`, `0x007DADE0`'s `fdivr` at `0x007DAF03`);
//! * the draw scale `Art::unit_scale` bakes into the model, which must equal the record scale.
//!
//! Also prints the model's bind-pose height and the drawn height (bind height * draw scale)
//! when `MODEL=1`. `scale_audit [map]`; skips the model part without a map.
//!
//! `SPELLFORCE_INSTALL` (+ `SPELLFORCE_CORPUS` for the map) required. A tool, not a gate.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::Art;
use std::collections::BTreeMap;
use std::path::PathBuf;

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn lua_table(vfs: &sf_io::vfs::Vfs, name: &str) -> Vec<(sf_lua::Value, sf_lua::Value)> {
    let bytes = vfs.read_virtual(name).expect(name);
    let mut state = sf_lua::State::new();
    sf_lua::install(&mut state);
    let out = if bytes.first() == Some(&0x1b) {
        sf_lua::run_bytecode(&mut state, name, &bytes)
    } else {
        sf_lua::run(&mut state, name, &bytes)
    }
    .expect(name);
    out.first()
        .and_then(sf_lua::Value::as_table)
        .map(|t| t.borrow().pairs())
        .unwrap_or_default()
}

fn number(v: &sf_lua::Value, field: &str) -> Option<f64> {
    v.as_table()?
        .borrow()
        .raw_get(&sf_lua::Value::str(field))
        .as_number()
}

fn text(v: &sf_lua::Value, field: &str) -> Option<String> {
    let s = v
        .as_table()?
        .borrow()
        .raw_get(&sf_lua::Value::str(field))
        .to_bytes()?;
    Some(String::from_utf8_lossy(&s).into_owned())
}

fn main() {
    let install = env_path("SPELLFORCE_INSTALL").expect("SPELLFORCE_INSTALL");
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    // The same mounts `Art::open` makes, for the shipped Lua tables.
    let mut vfs = sf_io::vfs::Vfs::new();
    let mut paks: Vec<PathBuf> = std::fs::read_dir(install.join("pak"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
        .collect();
    paks.sort();
    for pak in &paks {
        vfs.add_pak("", pak).unwrap();
    }

    // race -> equipmentscaling (percent)
    let race_scale: BTreeMap<u16, u16> = lua_table(&vfs, "script/sql_race.lua")
        .iter()
        .filter_map(|(k, v)| Some((k.as_number()? as u16, number(v, "equipmentscaling")? as u16)))
        .collect();

    // item id -> (race, animset, meshmalecold, cat, subcat)
    let items: BTreeMap<u16, (u16, String, String, u8, u8)> =
        lua_table(&vfs, "script/sql_item.lua")
            .iter()
            .filter_map(|(k, v)| {
                Some((
                    k.as_number()? as u16,
                    number(v, "race").unwrap_or(0.0) as u16,
                    text(v, "animset").unwrap_or_default(),
                    text(v, "meshmalecold").unwrap_or_default(),
                    number(v, "cat").unwrap_or(0.0) as u8,
                    number(v, "subcat").unwrap_or(0.0) as u8,
                ))
            })
            .map(|(id, race, animset, mesh, cat, subcat)| (id, (race, animset, mesh, cat, subcat)))
            .collect();

    let units: Vec<u16> = match std::env::var("UNITS") {
        Ok(v) if v.trim() == "ALL" => db
            .table(2024)
            .map(|t| {
                t.iter()
                    .filter_map(|r| r.u16("UnitID"))
                    .collect::<Vec<u16>>()
            })
            .unwrap_or_default(),
        Ok(v) => v
            .split(',')
            .filter_map(|u| u.trim().parse::<u16>().ok())
            .collect(),
        Err(_) => vec![0, 161, 349, 1099],
    };
    let only_mismatch = std::env::var("MISMATCH").is_ok();

    println!(
        "{:>6} {:>5} {:>5} {:>6} {:>8} {:>9} {:>10}  worn items (slot:id(race,ref,cat,mesh))",
        "unit", "creo", "scal", "crace", "creo_eq", "ours", "original"
    );
    for unit in &units {
        let unit = *unit;
        let urow = db
            .table(2024)
            .and_then(|t| t.iter().find(|r| r.u16("UnitID") == Some(unit)));
        let creo = urow.as_ref().and_then(|r| r.u16("CreoID"));
        let crow = db
            .table(2005)
            .and_then(|t| t.iter().find(|r| r.u16("CreoID") == creo));
        let scaling = crow.as_ref().and_then(|r| r.u16("Scaling"));
        let worn: Vec<(u8, u16)> = db
            .table(2025)
            .map(|t| {
                t.iter()
                    .filter(|r| r.u16("UnitID") == Some(unit))
                    .filter_map(|r| Some((r.u8("SlotType")?, r.u16("ItemID")?)))
                    .collect()
            })
            .unwrap_or_default();

        let crace = crow.as_ref().and_then(|r| r.u8("Race"));
        let creo_eq = crace
            .and_then(|r| race_scale.get(&u16::from(r)).copied())
            .unwrap_or(100);

        // The original's draw scale of the body: the record scale alone (0x007DA4B0 on the
        // record's +0x205 word; the per-slot walk 0x007DADE0 divides each slot's matrix by its
        // own object's reference and multiplies by the body's, so the body's factor is 1).
        let record = scaling.map_or(100, |s| s.clamp(50, 200)) as f32 / 100.0;
        let original = record;

        let worn_desc: Vec<String> = worn
            .iter()
            .map(|(slot, item)| match items.get(item) {
                Some((race, _animset, mesh, cat, _subcat)) => {
                    let registered = (*race != 0)
                        .then(|| race_scale.get(race).copied())
                        .flatten()
                        .unwrap_or(100);
                    format!("{slot}:{item}(r{race},ref{registered},cat{cat},{mesh})")
                }
                None => format!("{slot}:{item}"),
            })
            .collect();

        if only_mismatch && (art.unit_scale(unit) - original).abs() < 1e-4 {
            continue;
        }
        println!(
            "{:>6} {:>5} {:>5} {:>6} {:>8} {:>9.4} {:>10.4}  {}",
            unit,
            creo.map_or_else(|| "-".to_string(), |c| c.to_string()),
            scaling.map_or_else(|| "-".to_string(), |s| s.to_string()),
            crace.map_or_else(|| "-".to_string(), |r| r.to_string()),
            creo_eq,
            art.unit_scale(unit),
            original,
            worn_desc.join(" ")
        );
    }

    // Drawn heights (MODEL=1): every named unit's own model, loaded the way the scene loads
    // it (no map needed), plus the map's own figures for the same units when a map is given
    // (or the corpus' Greyfell).
    if std::env::var("MODEL").is_ok() {
        println!(
            "\n{:>6} {:>10} {:>10} {:>10}  model",
            "unit", "bind_h", "scale", "drawn_h"
        );
        for unit in &units {
            let Some(recipe) = art.recipe(*unit) else {
                continue;
            };
            let Ok(model) = sf_render::FigureModel::load(&art, &recipe) else {
                continue;
            };
            let scale = art.unit_scale(*unit);
            let drawn = model.height() * scale;
            println!(
                "{:>6} {:>10.3} {:>10.4} {:>10.3}  {}",
                unit,
                drawn / scale,
                scale,
                drawn,
                model.name
            );
        }
        let Some(corpus) = env_path("SPELLFORCE_CORPUS") else {
            return;
        };
        let map_path = std::env::args()
            .nth(1)
            .map(PathBuf::from)
            .unwrap_or_else(|| corpus.join("map/campaign/000_Greyfell.map"));
        let Ok(doc) = sf_map::MapDocument::load(&map_path) else {
            eprintln!("no map at {}", map_path.display());
            return;
        };
        let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
        let grid = sf_game::MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
        let mut world = sf_game::World::new(grid, sf_game::JobTable::from_millis(&[]));
        let units_cat = sf_game::units::UnitCatalog::from_database(&db);
        world.populate_from_map(&doc, &units_cat);
        let live_art = sf_render::LiveArt::from_map(&art, &doc);
        let live = sf_render::build_live_scene_with(&world, None, Some(&live_art)).unwrap();
        println!(
            "\n{:>6} {:>6} {:>10} {:>10} {:>10}",
            "unit", "fig", "bind_h", "scale", "drawn_h"
        );
        for fig in &live.figures {
            let Some(f) = world.figure(fig.index) else {
                continue;
            };
            if !units.contains(&f.unit_id) {
                continue;
            }
            let Some(model) = fig.model.and_then(|m| live.models.get(m)) else {
                continue;
            };
            // The bind pose's height: the model's own bounds are scaled already; re-derive
            // the bind height by dividing out the scale.
            let drawn = model.height();
            let bind = drawn / model.scale();
            println!(
                "{:>6} {:>6} {:>10.3} {:>10.4} {:>10.3}",
                f.unit_id,
                fig.index,
                bind,
                model.scale(),
                drawn
            );
        }
    }
}

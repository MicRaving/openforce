// SPDX-License-Identifier: GPL-3.0-or-later
//! Audit of a worker's carried-good meshes: their authored box, the body's bones and where the
//! good would sit on each candidate mount (RENDER-01-20).
//!
//! `carry_audit` with `SPELLFORCE_INSTALL` set. A tool, not a gate.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::math::{Mat4, Vec3};
use sf_render::scene::Skeleton;
use sf_render::Art;
use std::path::PathBuf;

fn main() {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").expect("install"));
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let stems = [
        "equipment_good_human_log",
        "equipment_good_human_stone",
        "equipment_good_human_fishnet_fish",
        "equipment_good_human_fishnet_empty",
        "equipment_good_human_hay",
        "equipment_good_human_meat",
        "equipment_good_human_berry",
        "equipment_good_human_mushroom",
        "equipment_good_human_iron",
        "equipment_good_human_mithrill",
        "equipment_good_human_aria",
        "equipment_good_human_lenya",
    ];
    for stem in stems {
        let Some(bytes) = art.read(&format!("mesh/{stem}.msb")) else {
            println!("{stem}: not shipped");
            continue;
        };
        let doc = match sf_assets::MsbDocument::parse(&bytes) {
            Ok(d) => d,
            Err(e) => {
                println!("{stem}: {e}");
                continue;
            }
        };
        let (mut lo, mut hi) = (
            Vec3::new(f32::MAX, f32::MAX, f32::MAX),
            Vec3::new(f32::MIN, f32::MIN, f32::MIN),
        );
        for sm in &doc.submeshes {
            for v in &sm.vertices {
                let p = Vec3::from_array(v.position);
                lo = Vec3::new(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z));
                hi = Vec3::new(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z));
            }
        }
        println!(
            "{stem}: box {:.2},{:.2},{:.2} .. {:.2},{:.2},{:.2}  size {:.2},{:.2},{:.2}",
            lo.x,
            lo.y,
            lo.z,
            hi.x,
            hi.y,
            hi.z,
            hi.x - lo.x,
            hi.y - lo.y,
            hi.z - lo.z
        );
    }
    if let Some(map) = std::env::var_os("MAP") {
        let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").expect("corpus"));
        let doc = sf_map::MapDocument::load(&corpus.join("map/campaign/000_Greyfell.map")).unwrap();
        let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
        let grid = sf_game::MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
        let mut world = sf_game::World::new(grid, sf_game::JobTable::from_millis(&[]));
        let units = sf_game::units::UnitCatalog::from_database(&db);
        world.populate_from_map(&doc, &units);
        let _ = map;
        for (index, f) in world.figures() {
            if let Some(recipe) = art.dress(f, sf_render::HeroLook::default()) {
                if recipe.meshes.iter().any(|m| m.contains("worker")) {
                    println!(
                        "figure {} unit {} meshes {:?} animset {} carry {:?}",
                        index, f.unit_id, recipe.meshes, recipe.animset, recipe.carry
                    );
                    let model = sf_render::FigureModel::load(&art, &recipe).unwrap();
                    println!("  clips {:?}", model.clip_kinds());
                    break;
                }
            }
        }
    }
    if std::env::var_os("TORCHES").is_some() {
        let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").expect("corpus"));
        let doc = sf_map::MapDocument::load(&corpus.join("map/campaign/000_Greyfell.map")).unwrap();
        let shapes = sf_render::objects::ObjectLibrary::load(&art);
        for p in sf_render::objects::map_placements(&doc) {
            let sf_render::objects::PlacedKind::Object(kind) = p.kind else {
                continue;
            };
            let Some(first) = shapes.object(kind).and_then(|o| o.meshes.first()) else {
                continue;
            };
            if first.contains("torch") || first.contains("fireplace") || first.contains("campfire")
            {
                println!("object {kind} {} at {:?} angle {}", first, p.cell, p.angle);
            }
        }
    }
    let body = std::env::var("BODY").unwrap_or_else(|_| "figure_human_worker".to_string());
    let Some(bor) = art.read(&format!("animation/{body}.bor")) else {
        println!("{body}: no .bor");
        return;
    };
    let doc = sf_assets::BorDocument::parse(&bor).unwrap();
    let skeleton = Skeleton::from_bor(&doc);
    let world = skeleton.world_reference();
    for (i, bone) in skeleton.bones.iter().enumerate() {
        if bone.name.is_empty() {
            continue;
        }
        let p = world
            .get(i)
            .copied()
            .unwrap_or(Mat4::IDENTITY)
            .transform_point(Vec3::ZERO);
        println!(
            "bone {i:3} {:30} at {:.2},{:.2},{:.2}",
            bone.name, p.x, p.y, p.z
        );
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! FACE-02-44: with HD models on, an avatar head's refined face stays under the hair pieces its
//! shipped face lies under (the owner's install clipped through the long-haired hero's strands).
//!
//! Skips without `SPELLFORCE_INSTALL` or a curated game folder with `models_hd`
//! (`OPENFORCE_GAMEDATA`, else the shard's own conversion - `GamedataDir::resolve_shard`, never
//! the player's per-user cache).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::figure::Weapon;
use sf_game::Figure;
use sf_render::face_head;
use sf_render::{Art, FigureModel, HeroLook};
use std::path::PathBuf;

fn hero() -> Figure {
    let mut equipment = [0u16; 16];
    equipment[1] = 684;
    equipment[2] = 578;
    Figure {
        equipment,
        melee: Weapon {
            kind: 3,
            ..Weapon::default()
        },
        ..Figure::default()
    }
}

/// The head part's triangles of a dressed hero (`None` when it has no head part).
fn head_of(model: &FigureModel) -> Option<(String, Vec<[u32; 3]>)> {
    let (part, stem) = model
        .name
        .split('+')
        .enumerate()
        .find(|(_, s)| s.contains("_head_"))?;
    let range = model.part_vertex_ranges()[part].clone();
    let tris = model
        .mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .copied()
        .filter(|t| t.iter().all(|v| range.contains(&(*v as usize))))
        .collect();
    Some((stem.to_string(), tris))
}

#[test]
fn no_refined_avatar_face_comes_through_hair_the_shipped_face_is_under() {
    let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(gamedata) = sf_assets::GamedataDir::resolve_shard() else {
        eprintln!(
            "skipped: no curated game folder ({})",
            sf_assets::SHARD_HINT
        );
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    sf_render::hd_models::set_gamedata_dir(gamedata);
    let (mut heads, mut refined, mut fixed) = (0usize, 0usize, 0usize);
    for female in [false, true] {
        for head in 1..=64u16 {
            let Some(recipe) = art.dress(&hero(), HeroLook { head, female }) else {
                continue;
            };
            sf_render::hd_models::set_hd_models(false);
            let Ok(shipped) = FigureModel::load(&art, &recipe) else {
                continue;
            };
            sf_render::hd_models::set_hd_models(true);
            let Ok(hd) = FigureModel::load(&art, &recipe) else {
                continue;
            };
            let (Some((_, shipped_tris)), Some((stem, hd_tris))) =
                (head_of(&shipped), head_of(&hd))
            else {
                continue;
            };
            heads += 1;
            if hd_tris.len() == shipped_tris.len() {
                continue; // no HD file for this head
            }
            refined += 1;
            let left = face_head::refined_under_hair(
                (&shipped.mesh.vertices, &shipped_tris),
                (&hd.mesh.vertices, &hd_tris),
            );
            assert!(
                left.is_empty(),
                "{stem}: {} refined vertices still come through hair the shipped face is under",
                left.len()
            );
            // The raw HD file did come through on the heads with hair over the face: count them.
            let raw = raw_head(&stem);
            if let Some(raw) = raw {
                let raw_tris = raw.indices.as_chunks::<3>().0;
                if !face_head::refined_under_hair(
                    (&shipped.mesh.vertices, &shipped_tris),
                    (&raw.vertices, raw_tris),
                )
                .is_empty()
                {
                    fixed += 1;
                }
            }
        }
    }
    eprintln!("HD-HAIR: {heads} heads, {refined} refined, {fixed} came through as shipped by the converter");
    if refined == 0 {
        eprintln!("skipped: no HD head in the game folder");
        return;
    }
    assert!(
        fixed > 0,
        "the rule had nothing to do on {refined} HD heads"
    );
}

/// The HD file's own mesh of `stem`, before any rule.
fn raw_head(stem: &str) -> Option<sf_render::scene::Mesh> {
    let dir = sf_render::hd_models::gamedata_dir()?;
    let sources = dir.sources();
    let bytes = sources.read(&format!("models_hd/{}.glb", stem.to_ascii_lowercase()))?;
    let hd = sf_assets::gltf::read_glb(&bytes).ok()?;
    Some(sf_render::hd_models::to_mesh(&hd, stem, true))
}

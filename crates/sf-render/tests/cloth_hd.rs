// SPDX-License-Identifier: GPL-3.0-or-later
//! The robes' cloth on the refined HD mesh (RENDER-10-H rule 2, r68): the patches of body a robe
//! shows - Tahira's calf through the slit, the male robes' knees - stay skinned on the HD twin as
//! they do on the shipped mesh. Before r68 the rule counted mesh edges, and on the 4x denser HD
//! robe of item 3264 her calf (submesh 3, the skin swatch) became skirt and swung with the hem as
//! a flat skin-coloured wedge (the owner's `Screenshots/cloth_glitch.png`).
//!
//! Its own test binary: the HD switch is process-wide. Skips without `SPELLFORCE_INSTALL` or the
//! curated game folder (`OPENFORCE_GAMEDATA`, else the shard's own conversion - never the player's
//! per-user cache: owner row 2026-11-25), and says so when the folder holds no HD mesh of these
//! figures.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_render::{hd_models, Art, FigureModel, HeroLook};
use std::collections::BTreeSet;
use std::path::PathBuf;

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

/// The skin swatch of the female robe atlas (item 3264's calf, measured r68: 206,153,115).
/// The skin swatch of the female robe atlas (item 3264's calf, measured r68: 206,153,115).
const SKIN: [i32; 3] = [206, 153, 115];
const SKIN_TOLERANCE: i32 = 16;

struct Cloth {
    vertices: usize,
    particles: usize,
    /// The submeshes that hold a cloth vertex.
    submeshes: BTreeSet<usize>,
    lowest: f32,
    /// The triangles with a cloth corner drawn with the robe atlas's skin swatch.
    skin: usize,
    /// The triangles with a cloth corner.
    tris: usize,
    /// The bind area the cloth covers, square metres (each triangle by its share of cloth
    /// corners).
    area: f32,
}

fn cross_len(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> f32 {
    let (u, w) = (
        [b[0] - a[0], b[1] - a[1], b[2] - a[2]],
        [c[0] - a[0], c[1] - a[1], c[2] - a[2]],
    );
    let x = [
        u[1] * w[2] - u[2] * w[1],
        u[2] * w[0] - u[0] * w[2],
        u[0] * w[1] - u[1] * w[0],
    ];
    (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt()
}

fn cloth(art: &Art, item: u16, female: bool) -> Cloth {
    let mut equipment = [0u16; 16];
    equipment[2] = item;
    let figure = sf_game::Figure {
        owner: 1,
        equipment,
        ..sf_game::Figure::default()
    };
    let recipe = art.dress(&figure, HeroLook { head: 1, female }).unwrap();
    let model = FigureModel::load(art, &recipe).unwrap();
    let mesh = &model.mesh;
    let source = model.cloth_source().expect("the robe keeps its skirt");
    let cloth_verts: BTreeSet<u32> = source.verts.iter().map(|v| v[0]).collect();
    let lowest = cloth_verts
        .iter()
        .map(|&v| mesh.vertices[v as usize].position[2])
        .fold(f32::MAX, f32::min);
    let (mut skin, mut tris, mut area) = (0, 0, 0.0f32);
    let mut submeshes = BTreeSet::new();
    for (n, sm) in mesh.submeshes.iter().enumerate() {
        let texels = model
            .materials
            .get(sm.material)
            .and_then(|m| m.texture)
            .and_then(|t| model.textures.get(t))
            .map(|tex| (tex, tex.texels().unwrap()));
        let range = &mesh.indices[sm.first_index..sm.first_index + sm.index_count];
        for t in range.as_chunks::<3>().0 {
            let corners = t.iter().filter(|i| cloth_verts.contains(i)).count();
            if corners == 0 {
                continue;
            }
            tris += 1;
            submeshes.insert(n);
            let [a, b, c] = [0, 1, 2].map(|k| mesh.vertices[t[k] as usize]);
            area += 0.5 * cross_len(a.position, b.position, c.position) * corners as f32 / 3.0;
            // The texel at the triangle's centre.
            let Some((tex, texels)) = &texels else {
                continue;
            };
            let uv = [0, 1].map(|k| (a.uv[k] + b.uv[k] + c.uv[k]) / 3.0);
            let (w, h) = (tex.width as usize, tex.height as usize);
            let x = ((uv[0].rem_euclid(1.0) * w as f32) as usize).min(w - 1);
            let y = ((uv[1].rem_euclid(1.0) * h as f32) as usize).min(h - 1);
            let at = (y * w + x) * 4;
            if texels[at..at + 3]
                .iter()
                .zip(SKIN)
                .all(|(&c, s)| (i32::from(c) - s).abs() <= SKIN_TOLERANCE)
            {
                skin += 1;
            }
        }
    }
    Cloth {
        vertices: mesh.vertices.len(),
        particles: source.particles.len(),
        submeshes,
        lowest,
        skin,
        tris,
        area,
    }
}

#[test]
fn the_hd_robes_keep_their_legs_and_knees_skinned() {
    let Some(art) = art() else { return };
    let Some(gamedata) = sf_assets::GamedataDir::resolve_shard() else {
        eprintln!(
            "skipped: no curated game folder ({})",
            sf_assets::SHARD_HINT
        );
        return;
    };
    art.set_curated_textures(Some(gamedata.clone()));
    hd_models::set_gamedata_dir(gamedata);
    let mut ran = 0usize;
    for (item, female) in [(3264u16, true), (573, false), (578, false)] {
        hd_models::set_hd_models(false);
        let shipped = cloth(&art, item, female);
        hd_models::set_hd_models(true);
        let hd = cloth(&art, item, female);
        hd_models::set_hd_models(false);
        if hd.vertices == shipped.vertices {
            eprintln!("robe {item}: no HD mesh of this figure in the curated folder; skipped");
            continue;
        }
        ran += 1;
        eprintln!(
            "robe {item}: particles {} -> {}, submeshes {:?} -> {:?}, area {:.3} -> {:.3} m2, \
             skin triangles {}/{} -> {}/{}",
            shipped.particles,
            hd.particles,
            shipped.submeshes,
            hd.submeshes,
            shipped.area,
            hd.area,
            shipped.skin,
            shipped.tris,
            hd.skin,
            hd.tris
        );
        // The calf the slit shows: on the shipped mesh 2 of Tahira's 118 cloth triangles touch
        // the skin swatch (the slit's rim); on the HD mesh the same share, not the calf's 56
        // of r67's rule.
        let share = |c: &Cloth| c.skin as f32 / c.tris.max(1) as f32;
        assert!(
            share(&hd) <= share(&shipped) + 0.01,
            "robe {item}: {} of {} HD cloth triangles are skin (shipped {} of {})",
            hd.skin,
            hd.tris,
            shipped.skin,
            shipped.tris
        );
        // The same cloth on both meshes: the same submeshes (r67's rule made the HD knees of
        // item 573 cloth, in submeshes 0 and 1) and the same bind area within the refinement's
        // smoothing.
        assert_eq!(hd.submeshes, shipped.submeshes, "robe {item}");
        assert!(
            (hd.area / shipped.area - 1.0).abs() <= 0.15,
            "robe {item}: cloth area {} vs shipped {}",
            hd.area,
            shipped.area
        );
        assert!(
            hd.lowest > 0.0,
            "robe {item}: a sole is cloth (bind z {})",
            hd.lowest
        );
    }
    if ran == 0 {
        eprintln!(
            "skipped: the curated folder holds no HD mesh of these figures ({})",
            sf_assets::SHARD_HINT
        );
    }
}

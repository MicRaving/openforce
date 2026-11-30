// SPDX-License-Identifier: GPL-3.0-or-later
//! A building's ring stands at its mesh origin (0x0086E740 kind 2, 0x0086ED90; marks-r64), so
//! the ring sits on the drawn building only where the body's own ground plan is centred on that
//! origin. Measured for every building kind of the install: the centre of the body's opaque
//! parts (the alpha-blended decal left out) against the mesh origin, in the mesh's own space -
//! the same gap at every angle the map turns the building by. The rule the ring had before
//! (the centre of the body's lowest vertices, r62) is measured beside it. Some kinds' bounds
//! stand off their origin (the human mine 3.7, the grain farm 3.6 units: a part at one side);
//! the engine puts their ring at the origin all the same. Skips without the install.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_render::objects::{drawable_of, ObjectLibrary, PlacedKind};
use sf_render::scene::{solid_of_mesh, Blend};
use sf_render::Art;

fn install() -> Option<PathBuf> {
    let path = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    path.join("pak").is_dir().then_some(path)
}

/// The centre of the opaque parts' x/z bounds, mesh space.
fn opaque_centre(scene: &sf_render::Scene, mesh: usize) -> Option<(f32, f32)> {
    let m = scene.meshes.get(mesh)?;
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for sm in &m.submeshes {
        let opaque = scene
            .materials
            .get(sm.material)
            .is_some_and(|mat| mat.blend != Blend::Alpha);
        if !opaque {
            continue;
        }
        for &i in &m.indices[sm.first_index..sm.first_index + sm.index_count] {
            let p = m.vertices[i as usize].position;
            lo = [lo[0].min(p[0]), lo[1].min(p[2])];
            hi = [hi[0].max(p[0]), hi[1].max(p[2])];
        }
    }
    (hi[0] >= lo[0]).then(|| ((lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5))
}

#[test]
fn every_buildings_body_is_centred_on_its_mesh_origin() {
    let Some(install) = install() else {
        println!("skip: SPELLFORCE_INSTALL is not set");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let library = ObjectLibrary::load(&art);
    let mut measured = 0;
    let mut owners = Vec::new();
    let mut boar_lowest = None;
    for kind in 1u8..=255 {
        if library.building(kind).is_none() {
            continue;
        }
        let Some(preview) = drawable_of(&art, &library, PlacedKind::Building(kind)) else {
            continue;
        };
        let Some(body) = preview.body else { continue };
        let Some((cx, cz)) = opaque_centre(&preview.scene, body) else {
            continue;
        };
        let gap = cx.hypot(cz);
        let lowest = solid_of_mesh(&preview.scene.meshes[body])
            .map(|s| (s.cx - cx).hypot(s.cy - cz))
            .unwrap_or(0.0);
        println!(
            "kind {kind}: origin to body {gap:.2}, lowest-vertices centre to body {lowest:.2}"
        );
        if kind == 66 {
            boar_lowest = Some(lowest);
        }
        // The owner's fourth report: the orc boar breeding, small headquarters and forge, the
        // player's kinds and the maps' own (no scaffold) alike.
        if [66, 109, 58, 106, 68, 112].contains(&kind) {
            owners.push((kind, gap));
        }
        measured += 1;
    }
    assert!(measured > 100, "only {measured} building bodies measured");
    assert_eq!(owners.len(), 6, "{owners:?}");
    for (kind, gap) in owners {
        assert!(gap < 1.2, "kind {kind}'s ring stands {gap:.2} off its body");
    }
    // In the mesh's own space the old rule is close on the boar breeding too: its miss of
    // several cells on the map (7.07 units on Eloni, `ring_orc_r64`) came from the decal the map
    // drapes into the body node, whose downhill corner was the "lowest" part on a slope.
    assert!(boar_lowest.is_some_and(|d| d < 1.0), "{boar_lowest:?}");
}

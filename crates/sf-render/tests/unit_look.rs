// SPDX-License-Identifier: GPL-3.0-or-later
//! The editor's requests (GAME-WINDOW, lane world-r51): `Art::unit_look` dresses a unit row
//! id into a posed, record-scaled model, and `Scene::of_model` frames it as a one-model
//! preview scene. Skips without the install.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::{Art, Camera, ClipKind, Vec3};
use std::path::PathBuf;

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

/// Some unit of the unit table dresses and scales: `unit_look` is `recipe` + `load` +
/// `unit_scale` in one call, and the model it returns poses.
#[test]
fn a_unit_row_dresses_into_a_scaled_model() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let look = (0..=300u16).find_map(|id| art.unit_look(id));
    let Some(model) = look else {
        panic!("no unit of the first 301 rows dresses into a model");
    };
    let posed = model.pose_looped(Some(ClipKind::Idle), 0.0, 0.0);
    assert!(!posed.is_empty());
    assert!(posed
        .iter()
        .all(|v| v.position.iter().all(|p| p.is_finite())));
}

/// `Scene::of_model` frames the posed model as the preview's only node: one skinned figure
/// node, its materials textured, the posed mesh the scene's first mesh.
#[test]
fn of_model_frames_one_posed_model() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(model) = (0..=300u16).find_map(|id| art.unit_look(id)) else {
        panic!("no unit dresses into a model");
    };
    let mesh_vertices = model.pose_looped(Some(ClipKind::Idle), 0.0, 0.0);
    let mut mesh = model.mesh.clone();
    mesh.vertices = mesh_vertices;
    let camera = Camera::look_at(Vec3::new(0.0, 1.0, -4.0), Vec3::new(0.0, 1.0, 0.0), Vec3::Y);
    let scene = sf_render::scene::Scene::of_model(&model, mesh, camera);
    assert_eq!(scene.nodes.len(), 1);
    assert!(scene.nodes[0].skinned);
    assert_eq!(scene.meshes.len(), 1);
    assert!(!scene.meshes[0].vertices.is_empty());
    assert!(!scene.materials.is_empty());
    assert!(
        scene.materials.iter().any(|m| m.texture.is_some()),
        "the preview's materials carry their textures"
    );
    assert_eq!(scene.camera.name, "unit preview");
}

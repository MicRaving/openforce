// SPDX-License-Identifier: GPL-3.0-or-later
//! Side-by-side captures of the shipped mesh and its HD `.glb` (ASSETS-03): `hdmesh_capture
//! <out_dir> <stem...>` with `SPELLFORCE_INSTALL`/`SPELLFORCE_CORPUS` set and `HD_DIR` the
//! curated folder that holds `models_hd/`.
//!
//! Each stem is shot twice from the same camera: `<stem>_original.png` from `mesh/<stem>.msb`
//! and `<stem>_hd.png` from `models_hd/<stem>.glb`. The owner's acceptance is the pair — a
//! house must stay straight, a tree and a figure must keep their silhouette. A tool, not a gate.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_assets::gltf::read_glb;
use sf_assets::MsbDocument;
use sf_render::math::{Mat4, Vec3};
use sf_render::scene::{Material, Mesh, Node, NodeKind, Scene};
use sf_render::{capture_scene, Art, Camera, CameraSpec, CaptureOutcome, CaptureRequest};
use std::path::{Path, PathBuf};

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).expect(name))
}

/// The renderer mesh of an HD file, by the game's own conversion, in neutral grey so the
/// silhouette and the shading are what the eye reads.
fn hd_mesh(doc: &sf_assets::gltf::HdMesh, name: &str) -> (Mesh, Vec<Material>) {
    let mesh = sf_render::hd_models::to_mesh(doc, name, false);
    let materials = doc
        .submeshes
        .iter()
        .map(|_| {
            let mut m = Material::from_block(None, None, &[0u8; 206]);
            m.base_color = [0.72, 0.70, 0.66, 1.0];
            m
        })
        .collect();
    (mesh, materials)
}

/// Frame a mesh from the front-left and shoot it.
fn shoot(out: &Path, label: &str, mesh: Mesh, materials: Vec<Material>) -> bool {
    if mesh.vertices.is_empty() {
        println!("{label}: empty mesh");
        return false;
    }
    let (lo, hi) = mesh.bounds().expect("bounds");
    let centre = (lo + hi).scale(0.5);
    let size = (hi - lo).length().max(1.0);
    let camera = Camera::look_at(
        centre + Vec3::new(size * 0.9, size * 0.7, -size * 1.1),
        centre,
        Vec3::Y,
    );
    let index = 0;
    let triangles = mesh.triangle_count() as u64;
    let vertices = mesh.vertices.len() as u64;
    let mut scene = Scene::empty();
    scene.camera = CameraSpec::named("hdmesh", camera);
    scene.stats.meshes = 1;
    scene.stats.nodes = 1;
    scene.stats.unique_vertices = vertices;
    scene.stats.drawn_vertices = vertices;
    scene.stats.drawn_triangles = triangles;
    scene.materials = materials;
    scene.nodes.push(Node {
        mesh: index,
        transform: Mat4::IDENTITY,
        kind: NodeKind::Object,
        label: label.to_string(),
        skinned: false,
    });
    scene.meshes.push(mesh.into());
    let image = out.join(format!("{label}.png"));
    let request = CaptureRequest {
        scene,
        image_path: image.clone(),
        metadata_path: out.join(format!("{label}.json")),
        width: 720,
        height: 540,
        tick: 0,
        sim_hash: "hdmesh-capture".to_string(),
        build: env!("CARGO_PKG_VERSION").to_string(),
    };
    match capture_scene(&request) {
        Ok(CaptureOutcome::Captured(_)) => {
            println!("{label}: wrote {}", image.display());
            true
        }
        Ok(CaptureOutcome::Skipped { reason }) => {
            println!("{label}: skipped ({reason})");
            false
        }
        Err(e) => {
            println!("{label}: failed ({e})");
            false
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = PathBuf::from(args.first().expect("out dir"));
    std::fs::create_dir_all(&out).unwrap();
    let install = env_path("SPELLFORCE_INSTALL");
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let hd_dir = std::env::var_os("HD_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("models_hd");

    for stem in args.iter().skip(1) {
        // The shipped mesh the HD file was made from: a skinned part's `skinning/b20` mesh,
        // else `mesh/` (the converter's choice, `apps/sfkit/src/hdmesh.rs`).
        let shipped = art
            .read(&format!("skinning/b20/{stem}.msb"))
            .or_else(|| art.read(&format!("mesh/{stem}.msb")));
        if let Some(bytes) = shipped {
            if let Ok(doc) = MsbDocument::parse(&bytes) {
                let (mesh, _gap) = Mesh::from_msb(&doc, stem.clone(), None);
                let materials = vec![
                    {
                        let mut m = Material::from_block(None, None, &[0u8; 206]);
                        m.base_color = [0.72, 0.70, 0.66, 1.0];
                        m
                    };
                    doc.submeshes.len().max(1)
                ];
                shoot(&out, &format!("{stem}_original"), mesh, materials);
            }
        }
        // The HD glb.
        let path = hd_dir.join(format!("{stem}.glb"));
        match std::fs::read(&path) {
            Ok(bytes) => match read_glb(&bytes) {
                Ok(doc) => {
                    let (mesh, materials) = hd_mesh(&doc, stem);
                    shoot(&out, &format!("{stem}_hd"), mesh, materials);
                }
                Err(e) => println!("{stem}: HD glb parse failed ({e})"),
            },
            Err(e) => println!("{stem}: no HD glb at {} ({e})", path.display()),
        }
    }
}

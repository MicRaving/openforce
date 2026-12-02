// SPDX-License-Identifier: GPL-3.0-or-later
//! Close-up captures of one mesh region: `hdmesh2_closeup <out_dir> <stem> <cx,cy,cz> <radius>`
//! with `SPELLFORCE_INSTALL`/`SPELLFORCE_CORPUS` and `HD_DIR` the curated folder holding
//! `models_hd/`. Shoots the shipped mesh and its HD `.glb` from the same camera framed on the
//! given sphere (the hdmesh2-r46 pillar check: a monument pillar must keep its straight form).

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

fn grey(doc_len: usize) -> Vec<Material> {
    vec![
        {
            let mut m = Material::from_block(None, None, &[0u8; 206]);
            m.base_color = [0.72, 0.70, 0.66, 1.0];
            m
        };
        doc_len.max(1)
    ]
}

fn shoot(out: &Path, label: &str, mesh: Mesh, materials: Vec<Material>, target: Vec3, radius: f32) {
    if mesh.vertices.is_empty() {
        println!("{label}: empty mesh");
        return;
    }
    // The camera looks at the target from the front-left, far enough to frame `radius`.
    let camera = Camera::look_at(
        target + Vec3::new(radius * 0.9, radius * 0.5, -radius * 1.2),
        target,
        Vec3::Y,
    );
    let triangles = mesh.triangle_count() as u64;
    let vertices = mesh.vertices.len() as u64;
    let mut scene = Scene::empty();
    scene.camera = CameraSpec::named("hdmesh2", camera);
    scene.stats.meshes = 1;
    scene.stats.nodes = 1;
    scene.stats.unique_vertices = vertices;
    scene.stats.drawn_vertices = vertices;
    scene.stats.drawn_triangles = triangles;
    scene.materials = materials;
    scene.nodes.push(Node {
        mesh: 0,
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
        sim_hash: "hdmesh2-closeup".to_string(),
        build: env!("CARGO_PKG_VERSION").to_string(),
    };
    match capture_scene(&request) {
        Ok(CaptureOutcome::Captured(_)) => println!("{label}: wrote {}", image.display()),
        Ok(CaptureOutcome::Skipped { reason }) => println!("{label}: skipped ({reason})"),
        Err(e) => println!("{label}: failed ({e})"),
    }
}

fn parse_target(s: &str) -> Vec3 {
    let parts: Vec<f32> = s.split(',').map(|p| p.trim().parse().unwrap()).collect();
    Vec3::new(parts[0], parts[1], parts[2])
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

    // args: <out> <stem> <cx,cy,cz> <radius> [<stem> <cx,cy,cz> <radius>...]
    let mut i = 1;
    while i + 2 < args.len() + 1 && i + 2 <= args.len() {
        let stem = &args[i];
        let target = parse_target(&args[i + 1]);
        let radius: f32 = args[i + 2].trim().parse().unwrap();
        i += 3;
        let shipped = art
            .read(&format!("skinning/b20/{stem}.msb"))
            .or_else(|| art.read(&format!("mesh/{stem}.msb")));
        let Some(bytes) = shipped else {
            println!("{stem}: no shipped mesh");
            continue;
        };
        let Ok(doc) = MsbDocument::parse(&bytes) else {
            println!("{stem}: unparseable");
            continue;
        };
        let (mesh, _) = Mesh::from_msb(&doc, stem.clone(), None);
        shoot(
            &out,
            &format!("{stem}_original"),
            mesh,
            grey(doc.submeshes.len()),
            target,
            radius,
        );
        let Ok(hd_bytes) = std::fs::read(hd_dir.join(format!("{stem}.glb"))) else {
            println!("{stem}: no HD glb");
            continue;
        };
        let Ok(hd) = read_glb(&hd_bytes) else {
            println!("{stem}: unparseable glb");
            continue;
        };
        let (mesh, materials) = {
            let m = sf_render::hd_models::to_mesh(&hd, stem, false);
            (m, grey(hd.submeshes.len()))
        };
        shoot(&out, &format!("{stem}_hd"), mesh, materials, target, radius);
    }
}

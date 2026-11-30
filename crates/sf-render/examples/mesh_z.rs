// SPDX-License-Identifier: GPL-3.0-or-later
//! Vertex height statistics of meshes (`mesh_z name...`): min, max and the most common heights.
//! A tool, not a gate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_assets::MsbDocument;
use sf_render::scene::Mesh;
use sf_render::Art;
use std::path::PathBuf;

fn main() {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    for name in std::env::args().skip(1) {
        let Some(bytes) = art.read(&format!("mesh/{name}.msb")) else {
            println!("{name}: not found");
            continue;
        };
        let doc = MsbDocument::parse(&bytes).unwrap();
        let (mesh, _) = Mesh::from_msb(&doc, name.clone(), None);
        let mut zs: Vec<f32> = mesh.vertices.iter().map(|v| v.position[2]).collect();
        zs.sort_by(f32::total_cmp);
        let mut hist: std::collections::BTreeMap<i32, usize> = Default::default();
        for z in &zs {
            *hist.entry((z * 20.0).round() as i32).or_default() += 1;
        }
        let mut top: Vec<_> = hist.into_iter().collect();
        top.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        let axis = |k: usize| {
            let mut v: Vec<f32> = mesh.vertices.iter().map(|v| v.position[k]).collect();
            v.sort_by(f32::total_cmp);
            (
                v.first().copied().unwrap_or(0.0),
                v.last().copied().unwrap_or(0.0),
            )
        };
        println!(
            "{name}: x {:.3}..{:.3} y {:.3}..{:.3} z {:.3} .. {:.3}, busiest (z, count): {:?}",
            axis(0).0,
            axis(0).1,
            axis(1).0,
            axis(1).1,
            zs.first().copied().unwrap_or(0.0),
            zs.last().copied().unwrap_or(0.0),
            top.iter()
                .take(8)
                .map(|(z, n)| (*z as f32 / 20.0, *n))
                .collect::<Vec<_>>()
        );
    }
}

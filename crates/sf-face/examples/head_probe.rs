// SPDX-License-Identifier: GPL-3.0-or-later
//! Survey of figure meshes for the face lane: per mesh and submesh, the vertex count, the texture,
//! the bones that carry the vertices, and how many vertices sit on the head bone.
//! `head_probe stem...` with `SPELLFORCE_CORPUS` set. A tool, not a gate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_assets::{BorDocument, BsiDocument, MsbDocument};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn main() {
    let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").unwrap());
    for stem in std::env::args().skip(1) {
        let msb = MsbDocument::load(&corpus.join(format!("skinning/b20/{stem}.msb"))).unwrap();
        let bsi = BsiDocument::load(&corpus.join(format!("skinning/b20/{stem}.bsi"))).unwrap();
        let bor = BorDocument::load(&corpus.join(format!("animation/{stem}.bor"))).ok();
        let names = bor.map(|b| b.bone_names()).unwrap_or_default();
        println!(
            "== {stem}: {} submeshes, {} bones",
            msb.submesh_count(),
            names.len()
        );
        for (s, sub) in msb.submeshes.iter().enumerate() {
            let map = bsi.map(s).unwrap_or(&[]);
            let mut per_bone: BTreeMap<String, usize> = BTreeMap::new();
            let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
            for v in &sub.vertices {
                let k = (0..4).max_by_key(|&k| v.weights[k]).unwrap();
                let id = map.get(v.bone_indices[k] as usize).copied().unwrap_or(9999);
                let name = names.get(id as usize).cloned().unwrap_or(format!("#{id}"));
                if name.ends_with(" Head") {
                    for a in 0..3 {
                        lo[a] = lo[a].min(v.position[a]);
                        hi[a] = hi[a].max(v.position[a]);
                    }
                }
                *per_bone.entry(name).or_default() += 1;
            }
            println!(
                "  [{s}] {:5} verts {:5} tris  tex {:?}",
                sub.vertex_count(),
                sub.triangle_count(),
                sub.material_texture_name()
            );
            let mut v: Vec<_> = per_bone.into_iter().collect();
            v.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
            for (n, c) in v.iter().take(5) {
                println!("       {c:5} on {n}");
            }
            if lo[0] < f32::MAX {
                println!("       head box {lo:?} .. {hi:?}");
            }
        }
    }
}

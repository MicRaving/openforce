// SPDX-License-Identifier: GPL-3.0-or-later
//! Finds coplanar, overlapping triangles between the parts of a building's drawable (the
//! cause of depth-fighting flicker). A tool, not a gate: `building_zfight [id ...]`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::objects::ObjectLibrary;
use sf_render::scene::Mesh;
use sf_render::Art;
use std::path::PathBuf;

type V3 = [f32; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

struct Tri {
    p: [V3; 3],
    n: V3,
}

fn tris(mesh: &Mesh) -> Vec<Tri> {
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter_map(|t| {
            let p = [
                mesh.vertices[t[0] as usize].position,
                mesh.vertices[t[1] as usize].position,
                mesh.vertices[t[2] as usize].position,
            ];
            let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
            let l = dot(n, n).sqrt();
            (l > 1e-6).then(|| Tri {
                p,
                n: [n[0] / l, n[1] / l, n[2] / l],
            })
        })
        .collect()
}

fn inside(t: &Tri, q: V3) -> bool {
    let s = [
        dot(cross(sub(t.p[1], t.p[0]), sub(q, t.p[0])), t.n),
        dot(cross(sub(t.p[2], t.p[1]), sub(q, t.p[1])), t.n),
        dot(cross(sub(t.p[0], t.p[2]), sub(q, t.p[2])), t.n),
    ];
    s.iter().all(|x| *x >= 0.0)
}

fn main() {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let library = ObjectLibrary::load(&art);
    let only: Vec<u8> = std::env::args()
        .skip(1)
        .filter_map(|a| a.parse().ok())
        .collect();
    let eps: f32 = std::env::var("EPS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.02);
    for id in 0..=255u8 {
        if !only.is_empty() && !only.contains(&id) {
            continue;
        }
        let Some(object) = library.building(id) else {
            continue;
        };
        let parts: Vec<(String, Vec<Tri>)> = object
            .meshes
            .iter()
            .filter(|n| !n.is_empty() && !n.starts_with('<') && !n.contains("frame"))
            .filter_map(|n| {
                let bytes = art
                    .read(&format!("mesh/{n}.msb"))
                    .or_else(|| art.read(&format!("skinning/b20/{n}.msb")))?;
                let doc = sf_assets::MsbDocument::parse(&bytes).ok()?;
                if std::env::var_os("MATS").is_some() {
                    for sm in &doc.submeshes {
                        let (b, o) = sf_render::scene::Blend::from_material_block(&sm.material_raw);
                        println!(
                            "  building {id} {n}: blend {b:?} opacity {o} depth_write {}",
                            sf_render::scene::Blend::block_writes_depth(&sm.material_raw)
                        );
                    }
                }
                let (m, _) = Mesh::from_msb(&doc, n.clone(), None);
                Some((n.clone(), tris(&m)))
            })
            .collect();
        let mut report = Vec::new();
        for i in 0..parts.len() {
            for j in 0..parts.len() {
                if i == j {
                    continue;
                }
                let mut hits = 0usize;
                for a in &parts[i].1 {
                    let c = [
                        (a.p[0][0] + a.p[1][0] + a.p[2][0]) / 3.0,
                        (a.p[0][1] + a.p[1][1] + a.p[2][1]) / 3.0,
                        (a.p[0][2] + a.p[1][2] + a.p[2][2]) / 3.0,
                    ];
                    if parts[j].1.iter().any(|b| {
                        dot(a.n, b.n).abs() > 0.995
                            && dot(sub(c, b.p[0]), b.n).abs() < eps
                            && (inside(b, c) || {
                                let flipped = Tri {
                                    p: [b.p[0], b.p[2], b.p[1]],
                                    n: [-b.n[0], -b.n[1], -b.n[2]],
                                };
                                inside(&flipped, c)
                            })
                    }) {
                        hits += 1;
                    }
                }
                if hits > 0 {
                    report.push(format!(
                        "  {} ({} tris) over {}: {hits} coplanar",
                        parts[i].0,
                        parts[i].1.len(),
                        parts[j].0
                    ));
                }
            }
        }
        println!(
            "building {id}: {} parts{}",
            parts.len(),
            if report.is_empty() { "" } else { " FIGHT" }
        );
        for r in report {
            println!("{r}");
        }
    }
}

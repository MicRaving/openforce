// SPDX-License-Identifier: GPL-3.0-or-later
//! A face head is lit like the figure it sits on (FACE-02-37, facelight-r70; owner 2026-11-18:
//! "substantially too bright light" on the new faces).
//!
//! The head is drawn by the figure's own pipeline (the object shader's light, ambient, night and
//! fog terms), so what can differ are the inputs it brings: its materials and its normals. The
//! test loads the bald hero with his head asset and checks:
//!
//! 1. every head part's material has the host face's lighting inputs: opaque white base colour,
//!    no self-illumination, not unlit; skin, mouth and teeth shade `Standard` like the host;
//! 2. the head's skin is lit with the shipped face's normals where it lies on it: the mean
//!    `head normal . shipped normal` at the nearest shipped point, over the head skin within
//!    [`SHIPPED_LIGHT_NEAR`] and facing the shipped side, is at least [`MIN_AGREEMENT`]. Base
//!    (61d72a83): 0.887 (the modelled head's own detailed normals), and the wulfgar chief's face
//!    skin read 1.46x the shipped face's in the same view by day, 1.45x at night (scenario
//!    `facelight_r70`); with FACE-02-37: 0.989, and 1.05x by day, 1.10x at night.
//!
//! Skips without `SPELLFORCE_INSTALL`, the HD host or the head asset in the curated game folder
//! (`OPENFORCE_GAMEDATA` or the shard's own conversion, never the player's per-user cache).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_face::head_asset::{read_glb, HeadAsset, Hide, PartKind};
use sf_game::figure::Weapon;
use sf_game::Figure;
use sf_render::face_head::{HeadHide, HeadInput, HeadPartInput, HeadPartKind, SHIPPED_LIGHT_NEAR};
use sf_render::face_morph::MorphEntry;
use sf_render::math::Mat4;
use sf_render::scene::{Blend, Shading, Vertex};
use sf_render::{Art, FigureModel, HeroLook};
use std::path::PathBuf;
use std::sync::Arc;

const HOST: &str = "figure_hero_male_head_bald";
/// The least mean agreement of the head skin's normals with the shipped face's under it.
const MIN_AGREEMENT: f64 = 0.98;

type V3 = [f32; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn len(a: V3) -> f32 {
    dot(a, a).sqrt()
}

fn unit(a: V3) -> V3 {
    let l = len(a).max(1e-12);
    a.map(|x| x / l)
}

/// Barycentric weights of `p` (on the plane of `abc`).
fn bary(p: V3, a: V3, b: V3, c: V3) -> [f32; 3] {
    let (v0, v1, v2) = (sub(b, a), sub(c, a), sub(p, a));
    let (d00, d01, d11) = (dot(v0, v0), dot(v0, v1), dot(v1, v1));
    let (d20, d21) = (dot(v2, v0), dot(v2, v1));
    let den = d00 * d11 - d01 * d01;
    if den.abs() < 1e-20 {
        return [1.0, 0.0, 0.0];
    }
    let v = (d11 * d20 - d01 * d21) / den;
    let w = (d00 * d21 - d01 * d20) / den;
    [1.0 - v - w, v, w]
}

/// The point of `abc` nearest `p`, as barycentric weights.
fn nearest(p: V3, a: V3, b: V3, c: V3) -> [f32; 3] {
    let w = bary(p, a, b, c);
    if w.iter().all(|x| *x >= 0.0) {
        return w;
    }
    let edge = |a: V3, b: V3| {
        let ab = sub(b, a);
        (dot(sub(p, a), ab) / dot(ab, ab).max(1e-20)).clamp(0.0, 1.0)
    };
    let at = |w: [f32; 3]| [0, 1, 2].map(|k| w[0] * a[k] + w[1] * b[k] + w[2] * c[k]);
    let t = [edge(a, b), edge(b, c), edge(c, a)];
    let cands = [
        [1.0 - t[0], t[0], 0.0],
        [0.0, 1.0 - t[1], t[1]],
        [t[2], 0.0, 1.0 - t[2]],
    ];
    *cands
        .iter()
        .min_by(|x, y| len(sub(p, at(**x))).total_cmp(&len(sub(p, at(**y)))))
        .unwrap()
}

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

/// The bytes of the head asset of [`HOST`]: `OPENFORCE_HEAD_DIR` (a loose review folder, the
/// switch the face lanes use), else the curated game folder's sources, so a packed `faces.ofpak`
/// serves it like a loose `faces/heads/`. The per-user cache is never read (owner row
/// 2026-11-25: a test routine works in its shard).
fn head_bytes() -> Option<Vec<u8>> {
    let file = format!("{}.glb", HOST.to_ascii_lowercase());
    if let Some(dir) = std::env::var_os("OPENFORCE_HEAD_DIR") {
        if let Ok(bytes) = std::fs::read(PathBuf::from(dir).join(&file)) {
            return Some(bytes);
        }
    }
    let gamedata = sf_assets::GamedataDir::resolve_shard()?;
    gamedata.sources().read(&format!("faces/heads/{file}"))
}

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

/// The renderer's form of a head asset (the app's conversion, `apps/openforce/src/play/face.rs`).
fn head_input(asset: HeadAsset) -> HeadInput {
    let kind = |p: PartKind| match p {
        PartKind::Skin => HeadPartKind::Skin,
        PartKind::Hair => HeadPartKind::Hair,
        PartKind::Eye => HeadPartKind::Eye,
        PartKind::Cornea => HeadPartKind::Cornea,
        PartKind::Teeth => HeadPartKind::Teeth,
        PartKind::Mouth => HeadPartKind::Mouth,
        PartKind::Lashes => HeadPartKind::Lashes,
        PartKind::Brows => HeadPartKind::Brows,
        PartKind::Lid => HeadPartKind::Lid,
    };
    let parts = asset
        .primitives
        .into_iter()
        .map(|p| {
            let mut morph: Vec<Vec<MorphEntry>> = vec![Vec::new(); p.positions.len()];
            for t in &p.targets {
                for d in &t.deltas {
                    if let Some(list) = morph.get_mut(d.vertex as usize) {
                        list.push(MorphEntry {
                            shape: t.shape as u32,
                            position: d.position,
                            normal: d.normal,
                        });
                    }
                }
            }
            HeadPartInput {
                kind: kind(p.part),
                vertices: p
                    .positions
                    .iter()
                    .zip(&p.normals)
                    .zip(&p.uvs)
                    .map(|((pos, n), uv)| Vertex {
                        position: *pos,
                        normal: *n,
                        uv: *uv,
                    })
                    .collect(),
                joints: p.joints,
                weights: p.weights,
                indices: p.indices,
                texture: p.base_colour,
                colour: p.colour_factor,
                morph,
            }
        })
        .collect();
    let column = |m: &[f32; 16]| {
        let mut out = [[0.0f32; 4]; 4];
        for (c, col) in out.iter_mut().enumerate() {
            for (r, v) in col.iter_mut().enumerate() {
                *v = m.get(c * 4 + r).copied().unwrap_or(0.0);
            }
        }
        Mat4(out)
    };
    HeadInput {
        host: asset.host,
        joints: asset.joints,
        inverse_bind: asset.inverse_bind.iter().map(column).collect(),
        hide: match asset.hide {
            Hide::HeadWeight(w) => HeadHide::HeadWeight(w),
            Hide::Triangles {
                ranges,
                host_triangles,
            } => HeadHide::Triangles {
                ranges,
                host_triangles,
            },
        },
        parts,
        cut: None,
        textures: asset
            .textures
            .into_iter()
            .map(|t| (t.width, t.height, t.rgba))
            .collect(),
        targets: sf_face::synth::N_SHAPES as u32,
    }
}

#[test]
fn the_head_is_lit_with_the_hosts_inputs() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    sf_render::hd_models::set_hd_models(true);
    let Some(gamedata) = sf_assets::GamedataDir::resolve_shard() else {
        eprintln!(
            "skipped: no curated game folder ({})",
            sf_assets::SHARD_HINT
        );
        return;
    };
    let sources = gamedata.sources();
    if gamedata.hd_model_bytes(&sources, HOST).is_none() {
        eprintln!("skipped: no models_hd/{HOST}.glb");
        return;
    }
    art.set_curated_textures(Some(gamedata.clone()));
    sf_render::hd_models::set_gamedata_dir(gamedata);
    let Some(bytes) = head_bytes() else {
        eprintln!("skipped: no head asset {HOST}.glb");
        return;
    };
    let asset = read_glb(&bytes).unwrap();
    let input = Arc::new(head_input(asset));
    sf_render::face_head::set_provider(move |stem: &str| {
        stem.eq_ignore_ascii_case(HOST).then(|| input.clone())
    });
    let model = (1..=32u16)
        .find_map(|head| {
            let look = HeroLook {
                head,
                female: false,
            };
            let model = FigureModel::load(&art, &art.dress(&hero(), look)?).ok()?;
            model.name.contains(HOST).then_some(model)
        })
        .unwrap_or_else(|| panic!("no hero look uses {HOST}"));
    let head = model.face_head().expect("the head is appended").clone();
    let bind = &model.mesh.vertices;

    // 1. The materials: the host face's lighting inputs.
    let host_face = model
        .mesh
        .submeshes
        .iter()
        .map(|s| &model.materials[s.material])
        .find(|m| m.name.as_deref().is_some_and(|n| n.contains(HOST)))
        .expect("the host face's material");
    for (m, kind) in &head.part_materials {
        let m = &model.materials[*m];
        assert_eq!(&m.base_color[..3], &host_face.base_color[..3], "{kind:?}");
        assert_eq!(m.self_illum, host_face.self_illum, "{kind:?}");
        assert_eq!(m.unlit, host_face.unlit, "{kind:?}");
        if !matches!(kind, HeadPartKind::Eye | HeadPartKind::Cornea) {
            assert_eq!(m.shading, Shading::Standard, "{kind:?}");
            assert_eq!(m.blend, Blend::Opaque, "{kind:?}");
        }
    }

    // 2. The normals: the shipped face's where the head skin lies on it.
    let hidden = head.hidden.clone();
    let mut shipped: Vec<[u32; 3]> = Vec::new();
    let mut skin: Vec<u32> = Vec::new();
    for s in &model.mesh.submeshes {
        let idx = &model.mesh.indices[s.first_index..s.first_index + s.index_count];
        for t in idx.as_chunks::<3>().0 {
            if t.iter().all(|i| hidden.contains(i)) {
                shipped.push(*t);
            }
        }
        if head
            .part_materials
            .iter()
            .any(|(m, k)| *m == s.material && k.takes_shipped_light())
        {
            skin.extend_from_slice(idx);
        }
    }
    skin.sort_unstable();
    skin.dedup();
    let (mut sum, mut n) = (0.0f64, 0usize);
    for v in &skin {
        let p = bind[*v as usize].position;
        let mut best = (f32::INFINITY, [0.0f32; 3]);
        for t in &shipped {
            let [a, b, c] = t.map(|i| bind[i as usize].position);
            let w = nearest(p, a, b, c);
            let q = [0, 1, 2].map(|k| w[0] * a[k] + w[1] * b[k] + w[2] * c[k]);
            let d = len(sub(p, q));
            if d < best.0 {
                let normal = [0, 1, 2].map(|k| {
                    (0..3)
                        .map(|j| w[j] * bind[t[j] as usize].normal[k])
                        .sum::<f32>()
                });
                best = (d, unit(normal));
            }
        }
        let own = unit(bind[*v as usize].normal);
        // Within the full-transfer reach, and on the side the shipped surface faces (a wall
        // turned away keeps its own normal by design).
        if best.0 <= SHIPPED_LIGHT_NEAR * 0.9 && dot(own, best.1) > 0.0 {
            sum += f64::from(dot(own, best.1));
            n += 1;
        }
    }
    let agreement = sum / n.max(1) as f64;
    eprintln!(
        "{}: {} head skin vertices, {n} on the shipped face; normal agreement {agreement:.4}",
        model.name,
        skin.len()
    );
    assert!(
        n * 2 > skin.len(),
        "most of the skin lies on the shipped face"
    );
    assert!(
        agreement >= MIN_AGREEMENT,
        "the head skin's normals are not the shipped face's: mean dot {agreement:.3} (at least {MIN_AGREEMENT})"
    );
}

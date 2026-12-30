// SPDX-License-Identifier: GPL-3.0-or-later
//! facelock63 (owner 2026-12-12: "the facial animations substantially change the face of some
//! characters (e.g. the preselected avatar), including facial proportions and eye colour").
//!
//! The default avatar (the creation screen's first head, `HeroLook::default()`) is loaded with its
//! head asset, and the face it shows with every shape at rest is compared with the shipped face
//! the head replaces, both posed alike (`FigureModel::pose` keeps the shipped face,
//! `FigureModel::pose_face` shows the head):
//!
//! 1. **Shape.** The head's face skin (its largest skin part) lies on the shipped face away from
//!    the eyes and the mouth (beyond [`FEATURE_BAND`] of them, at least half the skin): every
//!    vertex within [`ON_SURFACE`] of it, except the few the hair treatment tucks behind a hair
//!    piece (FACE-02-43), which lie under that hair. Round the openings the modelled lids and lips
//!    keep their shape (the shipped face has only paint there). Before facelock63 the skin stood
//!    0.4-15 mm off it (median 2.9 mm).
//! 2. **Eye colour.** Nothing is drawn over the painted iris: no cornea part, and every head part
//!    draws opaque at full alpha (the cornea's lit white at alpha 0.12 turned the brown iris
//!    blue-grey).
//! 3. **Skin paint.** The head's skin texture at each face-skin vertex is the shipped face's
//!    texture at the same point: the same tone (mean difference per channel at most
//!    [`PAINT_BIAS`]) and the same features (median difference at most [`PAINT_MEDIAN`]).
//! 4. **Motion.** A shape still moves the face: `jawOpen` at full weight moves the chin.
//!
//! Skips without `SPELLFORCE_INSTALL` or the head asset in the curated game folder
//! (`OPENFORCE_GAMEDATA` or the shard's own conversion).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_face::head_asset::{read_glb, HeadAsset, Hide, PartKind};
use sf_game::figure::Weapon;
use sf_game::Figure;
use sf_render::face_head::{HeadHide, HeadInput, HeadPartInput, HeadPartKind};
use sf_render::face_morph::MorphEntry;
use sf_render::math::Mat4;
use sf_render::scene::{Blend, Vertex};
use sf_render::{Art, FigureModel, HeroLook};
use std::path::PathBuf;
use std::sync::Arc;

type V3 = [f32; 3];

/// How far a face-skin vertex at rest may lie from the shipped face (metres): float noise.
const ON_SURFACE: f32 = 5e-5;
/// The largest share of face-skin vertices that may lie off it: the hair treatment's tucked ones,
/// held `TUCK_CLEARANCE` (1.5 mm) behind a hair piece that lies on the skin (measured: 72 of 1321).
const TUCKED_SHARE: f64 = 0.1;
/// How far off the shipped face a tucked vertex may lie (metres; measured 2.02 mm).
const TUCKED_MAX: f32 = 0.003;
/// The least share of the face skin that lies away from the eyes and the mouth and is checked
/// (the modelled head is densest round its openings; measured 1321 of 2972).
const CHECKED_SHARE: f64 = 0.35;
/// Face skin this close to the rim of an opening (a border vertex of the skin next to an eye, the
/// mouth's inside or the teeth) is the band that keeps its modelled shape (`RIM_SNAP`, 16 mm, of
/// `sf_render::face_head`, and 2 mm for the posed figure's float noise and the sockets' rims).
const FEATURE_BAND: f32 = 0.018;
/// A border vertex of the face skin this close to a feature is a rim (`RIM_NEAR`, 4 mm, and a
/// margin).
const RIM_REACH: f32 = 0.006;
/// The largest mean difference per channel (0-255) between the head's skin paint and the shipped
/// paint at the same point: a head painted from another skin texture (another head's, a darker or
/// paler skin) is off by many tens. Measured on the default avatar away from the eyes and the
/// mouth: (-14, -9, -6) - the bake is a little darker than the shipped paint, FACE-02's open
/// "baked skin brightness" item (an offline bake, not the run-time path this test guards).
const PAINT_BIAS: i32 = 16;
/// The largest median of the per-point largest channel difference. The bake (1024 texels) and the
/// shipped face (256) register within a texel or two, and a stubbled face's paint changes fast:
/// measured 19 (the bake is FACE-02-30's, not this lane's).
const PAINT_MEDIAN: i32 = 28;
/// The side of the square the paint is averaged over, in UV (4 texels of the 256-texel face).
const AREA: f32 = 4.0 / 256.0;

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn len(a: V3) -> f32 {
    dot(a, a).sqrt()
}

/// Whether the segment `from..to` meets triangle `abc` past its first 0.2 mm.
fn segment_hits(from: V3, to: V3, a: V3, b: V3, c: V3) -> bool {
    let cross = |u: V3, v: V3| {
        [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ]
    };
    let dir = sub(to, from);
    let length = len(dir);
    if length <= 1e-6 {
        return false;
    }
    let (e1, e2) = (sub(b, a), sub(c, a));
    let p = cross(dir, e2);
    let det = dot(e1, p);
    if det.abs() < 1e-12 {
        return false;
    }
    let s = sub(from, a);
    let u = dot(s, p) / det;
    let q = cross(s, e1);
    let v = dot(dir, q) / det;
    let t = dot(e2, q) / det;
    (0.0..=1.0).contains(&u) && v >= 0.0 && u + v <= 1.0 && t > 0.0002 / length && t <= 1.0
}

/// The point of triangle `abc` nearest `p` and its barycentric weights.
fn closest(p: V3, a: V3, b: V3, c: V3) -> (V3, [f32; 3]) {
    let ab = sub(b, a);
    let ac = sub(c, a);
    let n = [
        ab[1] * ac[2] - ab[2] * ac[1],
        ab[2] * ac[0] - ab[0] * ac[2],
        ab[0] * ac[1] - ab[1] * ac[0],
    ];
    let nn = dot(n, n);
    if nn > 1e-20 {
        let t = dot(sub(p, a), n) / nn;
        let q = [p[0] - n[0] * t, p[1] - n[1] * t, p[2] - n[2] * t];
        let (v0, v1, v2) = (ab, ac, sub(q, a));
        let (d00, d01, d11) = (dot(v0, v0), dot(v0, v1), dot(v1, v1));
        let (d20, d21) = (dot(v2, v0), dot(v2, v1));
        let den = d00 * d11 - d01 * d01;
        let v = (d11 * d20 - d01 * d21) / den;
        let w = (d00 * d21 - d01 * d20) / den;
        if v >= 0.0 && w >= 0.0 && v + w <= 1.0 {
            return (q, [1.0 - v - w, v, w]);
        }
    }
    let seg = |a: V3, b: V3| {
        let ab = sub(b, a);
        let t = (dot(sub(p, a), ab) / dot(ab, ab).max(1e-20)).clamp(0.0, 1.0);
        ([a[0] + ab[0] * t, a[1] + ab[1] * t, a[2] + ab[2] * t], t)
    };
    let (q0, t0) = seg(a, b);
    let (q1, t1) = seg(b, c);
    let (q2, t2) = seg(c, a);
    [
        (q0, [1.0 - t0, t0, 0.0]),
        (q1, [0.0, 1.0 - t1, t1]),
        (q2, [t2, 0.0, 1.0 - t2]),
    ]
    .into_iter()
    .min_by(|x, y| len(sub(p, x.0)).total_cmp(&len(sub(p, y.0))))
    .unwrap()
}

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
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

/// The texel of `texels` (`w` x `h` RGBA8) at `uv` (wrapped, nearest).
fn texel(texels: &[u8], w: u32, h: u32, uv: [f32; 2]) -> [i32; 3] {
    let x = ((uv[0].rem_euclid(1.0) * w as f32) as u32).min(w - 1);
    let y = ((uv[1].rem_euclid(1.0) * h as f32) as u32).min(h - 1);
    let o = ((y * w + x) * 4) as usize;
    [0, 1, 2].map(|c| i32::from(texels[o + c]))
}

/// The mean paint of `texels` round `uv` over [`AREA`] of the texture's width: the shipped face is
/// 256 texels wide and the head's bake 1024, so a texel each would compare a stubble grain with
/// the bake's filtered stubble.
fn area(texels: &[u8], w: u32, h: u32, uv: [f32; 2]) -> [i32; 3] {
    let mut sum = [0i32; 3];
    let mut n = 0;
    for dy in -2..=2 {
        for dx in -2..=2 {
            let at = [
                uv[0] + dx as f32 * AREA / 4.0,
                uv[1] + dy as f32 * AREA / 4.0,
            ];
            let t = texel(texels, w, h, at);
            for c in 0..3 {
                sum[c] += t[c];
            }
            n += 1;
        }
    }
    sum.map(|s| s / n)
}

/// Install the head provider once for the tests in this file (the provider is process-global
/// and set at most once): any head asset in the curated game folder, read on first request.
fn install_provider() {
    type Cache = std::sync::Mutex<std::collections::BTreeMap<String, Option<Arc<HeadInput>>>>;
    static CACHE: std::sync::OnceLock<Cache> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    sf_render::face_head::set_provider(move |s: &str| {
        let stem = s.to_ascii_lowercase();
        let mut map = cache.lock().ok()?;
        map.entry(stem.clone())
            .or_insert_with(|| {
                let gamedata = sf_assets::GamedataDir::resolve_shard()?;
                let bytes = gamedata
                    .sources()
                    .read(&format!("faces/heads/{stem}.glb"))?;
                read_glb(&bytes).ok().map(|a| Arc::new(head_input(a)))
            })
            .clone()
    });
    sf_render::face_head::set_loading(sf_render::face_head::HeadLoading::OnRequest);
}

#[test]
fn the_default_avatars_head_at_rest_is_the_shipped_face() {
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
    art.set_curated_textures(Some(gamedata.clone()));
    sf_render::hd_models::set_gamedata_dir(gamedata.clone());
    let sources = gamedata.sources();
    // The creation screen's first head: the preselected avatar.
    let recipe = art.dress(&hero(), HeroLook::default()).unwrap();
    let host = recipe
        .meshes
        .iter()
        .find(|m| m.contains("_head_"))
        .expect("the avatar wears a head")
        .clone();
    if sources
        .read(&format!("faces/heads/{}.glb", host.to_ascii_lowercase()))
        .is_none()
    {
        eprintln!("skipped: no head asset {host}.glb");
        return;
    }
    install_provider();
    let model = sf_render::face_head::with_heads(|| FigureModel::load(&art, &recipe)).unwrap();
    let head = model.face_head().expect("the head is appended").clone();
    let hidden = head.hidden.clone();

    // The shipped face the head replaces - with what of it stays drawn in the head's gaps - and the
    // head's parts by kind.
    let mut shipped: Vec<([u32; 3], usize)> = Vec::new();
    let mut parts: Vec<(HeadPartKind, usize, Vec<u32>)> = Vec::new();
    for s in &model.mesh.submeshes {
        let idx = &model.mesh.indices[s.first_index..s.first_index + s.index_count];
        for t in idx.as_chunks::<3>().0 {
            if t.iter().all(|i| hidden.contains(i)) || head.stand_ins.contains(t) {
                shipped.push((*t, s.material));
            }
        }
        if let Some((_, k)) = head.part_materials.iter().find(|(m, _)| *m == s.material) {
            let mut v = idx.to_vec();
            v.sort_unstable();
            v.dedup();
            parts.push((*k, s.material, v));
        }
    }
    assert!(!shipped.is_empty(), "the head hides the shipped face");

    // 1. Shape, at rest and posed alike.
    let zeros = vec![0.0f32; sf_face::synth::N_SHAPES];
    let still = model.pose(None, 0.0, 0.0);
    let rest = model.pose_face(None, 0.0, 0.0, &zeros);
    let (_, skin_material, face) = parts
        .iter()
        .filter(|(k, ..)| *k == HeadPartKind::Skin)
        .max_by_key(|(.., v)| v.len())
        .expect("a skin part")
        .clone();
    let nearest = |p: V3| {
        shipped
            .iter()
            .map(|(t, m)| {
                let [a, b, c] = t.map(|i| still[i as usize].position);
                let (q, w) = closest(p, a, b, c);
                (len(sub(p, q)), *t, w, *m)
            })
            .min_by(|x, y| x.0.total_cmp(&y.0))
            .unwrap()
    };
    let mut off: Vec<f32> = Vec::new();
    let skin_tex = model.materials[skin_material]
        .texture
        .expect("the skin is painted");
    let skin = model.textures[skin_tex].texels().unwrap();
    let (sw, sh) = (
        model.textures[skin_tex].width,
        model.textures[skin_tex].height,
    );
    let mut paint: Vec<i32> = Vec::new();
    let mut bias = [0i64; 3];
    // The eyes, the mouth's inside and the teeth: the modelled features whose rims keep their
    // modelled shape (the shipped face has only paint there).
    let features: Vec<V3> = parts
        .iter()
        .filter(|(k, ..)| {
            matches!(
                k,
                HeadPartKind::Eye | HeadPartKind::Mouth | HeadPartKind::Teeth
            )
        })
        .flat_map(|(.., vs)| vs.iter().map(|v| rest[*v as usize].position))
        .collect();
    // The rims: the face skin's border vertices next to a feature.
    let mut edges = std::collections::BTreeMap::<(u32, u32), u32>::new();
    for s in model
        .mesh
        .submeshes
        .iter()
        .filter(|s| s.material == skin_material)
    {
        let idx = &model.mesh.indices[s.first_index..s.first_index + s.index_count];
        for t in idx.as_chunks::<3>().0 {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                *edges.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
    }
    let rims: Vec<V3> = edges
        .iter()
        .filter(|(_, n)| **n == 1)
        .flat_map(|((a, b), _)| [*a, *b])
        .map(|v| rest[v as usize].position)
        .filter(|p| features.iter().any(|f| len(sub(*f, *p)) <= RIM_REACH))
        .collect();
    let mut checked = 0usize;
    for v in &face {
        let p = rest[*v as usize].position;
        if rims.iter().any(|r| len(sub(*r, p)) < FEATURE_BAND) {
            continue;
        }
        checked += 1;
        let (d, t, w, m) = nearest(p);
        if d > ON_SURFACE {
            off.push(d);
            continue;
        }
        // 3. The paint at the same point.
        let Some(tex) = model.materials[m].texture else {
            continue;
        };
        let shipped_tex = &model.textures[tex];
        let Ok(texels) = shipped_tex.texels() else {
            continue;
        };
        let uv = [0, 1].map(|k| {
            (0..3)
                .map(|j| w[j] * model.mesh.vertices[t[j] as usize].uv[k])
                .sum::<f32>()
        });
        let a = area(&texels, shipped_tex.width, shipped_tex.height, uv);
        let b = area(&skin, sw, sh, model.mesh.vertices[*v as usize].uv);
        for c in 0..3 {
            bias[c] += i64::from(b[c] - a[c]);
        }
        paint.push((0..3).map(|c| (a[c] - b[c]).abs()).max().unwrap());
    }
    off.sort_by(f32::total_cmp);
    let share = off.len() as f64 / checked.max(1) as f64;
    eprintln!(
        "{}: face skin {} vertices, {checked} away from the eyes and the mouth, {} of them off the shipped face (largest {:.2} mm)",
        model.name,
        face.len(),
        off.len(),
        off.last().copied().unwrap_or(0.0) * 1000.0
    );
    assert!(
        checked as f64 >= CHECKED_SHARE * face.len() as f64,
        "only {checked} of {} face-skin vertices lie away from the eyes and the mouth",
        face.len()
    );
    assert!(
        share <= TUCKED_SHARE && off.last().is_none_or(|d| *d <= TUCKED_MAX),
        "{} of {checked} face-skin vertices lie off the shipped face at rest (median {:.2} mm, largest {:.2} mm)",
        off.len(),
        off.get(off.len() / 2).copied().unwrap_or(0.0) * 1000.0,
        off.last().copied().unwrap_or(0.0) * 1000.0
    );
    let count = paint.len().max(1) as i64;
    let bias = bias.map(|b| b / count);
    paint.sort_unstable();
    let median = paint.get(paint.len() / 2).copied().unwrap_or(255);
    eprintln!(
        "skin paint: {} samples, mean bias (head - shipped) {bias:?}, median channel difference {median}",
        paint.len()
    );
    assert!(
        bias.iter().all(|b| b.abs() <= i64::from(PAINT_BIAS)),
        "the head's skin is painted in another tone than the shipped face: {bias:?}"
    );
    assert!(
        median <= PAINT_MEDIAN,
        "the head's skin paint differs from the shipped face's: median {median}"
    );

    // 2. Eye colour: nothing over the painted iris.
    for (m, kind) in &head.part_materials {
        assert_ne!(
            *kind,
            HeadPartKind::Cornea,
            "a cornea is drawn over the iris"
        );
        let m = &model.materials[*m];
        assert_eq!(m.blend, Blend::Opaque, "{kind:?} is blended");
        assert_eq!(m.base_color[3], 1.0, "{kind:?} is not at full alpha");
    }

    // 5. Hairline (facepolish79, avatarface80): replaced shipped triangles over 3 mm in
    // front of the modelled skin at rest. The brow strands hang over the forehead;
    // hiding them showed skin patches through the torn hairline. The signed-front
    // clause now shows every strand in front of still skin, near a border vertex or
    // not: the second fit is border-aware (border vertices keep the whole replaced
    // set as targets, interior vertices only the triangles that stay hidden), so
    // showing them does not move the seam's rim band (face_head_seam's 2 mm bound).
    // Paint inside the openings stands behind the modelled lids and lips, so it is
    // not counted here.
    {
        let skin_mats: Vec<usize> = parts
            .iter()
            .filter(|(k, ..)| *k == HeadPartKind::Skin)
            .map(|(_, m, _)| *m)
            .collect();
        let skin_tris: Vec<([V3; 3], [V3; 3])> = model
            .mesh
            .submeshes
            .iter()
            .filter(|s| skin_mats.contains(&s.material))
            .flat_map(|s| {
                model.mesh.indices[s.first_index..s.first_index + s.index_count]
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .copied()
            })
            .map(|t| {
                (
                    t.map(|i| rest[i as usize].position),
                    t.map(|i| rest[i as usize].normal),
                )
            })
            .collect();
        let mut in_front = 0usize;
        for (t, _) in &shipped {
            let [a, b, c] = t.map(|i| still[i as usize].position);
            let centre = [
                (a[0] + b[0] + c[0]) / 3.0,
                (a[1] + b[1] + c[1]) / 3.0,
                (a[2] + b[2] + c[2]) / 3.0,
            ];
            let mut best: Option<(f32, f32, V3)> = None;
            for (st, sn) in &skin_tris {
                let (q, w) = closest(centre, st[0], st[1], st[2]);
                let d = len(sub(centre, q));
                if best.is_none_or(|(e, _, _)| d < e) {
                    let n = [0, 1, 2].map(|k| w[0] * sn[0][k] + w[1] * sn[1][k] + w[2] * sn[2][k]);
                    let nl = len(n).max(1e-9);
                    let n = n.map(|c| c / nl);
                    let signed = dot(sub(centre, q), n);
                    best = Some((d, signed, n));
                }
            }
            // Heroface81: a strand is a layer - shipped surface lies straight behind it (the
            // forehead it hangs over). A replaced triangle in front of the skin with nothing
            // shipped behind it is the shipped face itself off a modelled opening's recess (the
            // inner eye corners): drawn, it showed the painted eye's corner fragments.
            let Some((_, signed, n)) = best.filter(|(_, s, _)| *s > 0.003) else {
                continue;
            };
            let to = sub(centre, n.map(|c| c * (signed + 0.0025)));
            let layer = shipped.iter().any(|(o, _)| {
                o != t && {
                    let [p, q, r] = o.map(|i| still[i as usize].position);
                    segment_hits(centre, to, p, q, r)
                }
            });
            if layer {
                in_front += 1;
            }
        }
        eprintln!("hairline: {in_front} replaced triangles over 3 mm in front of the skin");
        assert!(
            in_front == 0,
            "{in_front} shipped strands hidden behind the modelled skin (avatarface80: no strand in front of still skin may stay hidden, border-aware fit)"
        );
    }

    // 4. Motion: the jaw still opens.
    let mut open = zeros.clone();
    open[sf_face::synth::shape_index("jawOpen").unwrap()] = 1.0;
    let opened = model.pose_face(None, 0.0, 0.0, &open);
    let moved = face
        .iter()
        .map(|v| {
            len(sub(
                opened[*v as usize].position,
                rest[*v as usize].position,
            ))
        })
        .fold(0.0f32, f32::max);
    assert!(moved > 0.005, "jawOpen moves the face by {moved} m");
}

/// Facepolish79: Rohen's shipped chin triangles are not left behind as dark shards when
/// the modelled jaw opens. A floater is a shipped triangle of Rohen's head part that
/// stays drawn in the headed model, lies within 2 mm of the modelled skin at rest, and
/// over 3 mm from it at `jawOpen` 1 (the host mesh does not follow the head's morphs).
/// Measured 95 before the fix (91 of them on the asset's hide list, kept drawn by
/// `leaves_shown` or the layer rule); the pin is what remains at the jawline (pose
/// divergence between bind and posed distances, a hair-piece triangle, and jaw triangles
/// never on the hide list, which the rider rule does not touch).
#[test]
fn rohens_shipped_chin_is_not_left_behind_when_the_jaw_opens() {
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
    art.set_curated_textures(Some(gamedata.clone()));
    sf_render::hd_models::set_gamedata_dir(gamedata.clone());
    install_provider();
    let rohen = Figure {
        owner: 0,
        unit_id: 1377,
        ..Figure::default()
    };
    let recipe = art.dress(&rohen, HeroLook::default()).unwrap();
    let plain = FigureModel::load(&art, &recipe).unwrap();
    let headed = sf_render::face_head::with_heads(|| FigureModel::load(&art, &recipe)).unwrap();
    let Some(head) = headed.face_head() else {
        eprintln!("skipped: no head asset for Rohen in this gamedata");
        return;
    };
    let part = plain
        .name
        .split('+')
        .position(|s| s.eq_ignore_ascii_case("figure_boss_rohen"))
        .expect("Rohen's head part");
    let range = plain.part_vertex_ranges()[part].clone();
    let tris: Vec<[u32; 3]> = plain
        .mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .copied()
        .filter(|t| t.iter().all(|v| range.contains(&(*v as usize))))
        .collect();
    let drawn: std::collections::HashSet<[u32; 3]> = headed
        .mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .copied()
        .collect();
    let zeros = vec![0.0f32; sf_face::synth::N_SHAPES];
    let mut jaw = zeros.clone();
    jaw[sf_face::synth::shape_index("jawOpen").unwrap()] = 1.0;
    let rest = headed.pose_face(None, 0.0, 0.0, &zeros);
    let opened = headed.pose_face(None, 0.0, 0.0, &jaw);
    let host = headed.pose(None, 0.0, 0.0);
    let skin_tris = |pose: &[Vertex]| -> Vec<[V3; 3]> {
        headed
            .mesh
            .submeshes
            .iter()
            .filter(|s| {
                head.part_materials
                    .iter()
                    .any(|(m, k)| *m == s.material && *k == HeadPartKind::Skin)
            })
            .flat_map(|s| {
                headed.mesh.indices[s.first_index..s.first_index + s.index_count]
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .copied()
            })
            .map(|t| t.map(|i| pose[i as usize].position))
            .collect()
    };
    let skin_rest = skin_tris(&rest);
    let skin_jaw = skin_tris(&opened);
    let nearest_d = |tris: &[[V3; 3]], p: V3| -> f32 {
        tris.iter()
            .map(|t| len(sub(p, closest(p, t[0], t[1], t[2]).0)))
            .fold(f32::INFINITY, f32::min)
    };
    let mut floaters = 0usize;
    for t in &tris {
        if !drawn.contains(t) {
            continue;
        }
        let [a, b, c] = t.map(|i| host[i as usize].position);
        let centre = [
            (a[0] + b[0] + c[0]) / 3.0,
            (a[1] + b[1] + c[1]) / 3.0,
            (a[2] + b[2] + c[2]) / 3.0,
        ];
        if nearest_d(&skin_rest, centre) <= 0.002 && nearest_d(&skin_jaw, centre) > 0.003 {
            floaters += 1;
        }
    }
    eprintln!("rohen jaw floaters: {floaters} (95 before facepolish79)");
    assert!(
        floaters <= 10,
        "{floaters} shipped triangles left behind by the open jaw (pin 10: jawline pose divergence - two of them within 0.1 mm of the 2 mm rest bound in the posed measure - a hair piece, unlisted jaw triangles, seam-border triangles the rider pass must not hide, and one more borderline triangle since avatarface80's border-aware fit moved the interior skin off the shown strands by ~1 mm)"
    );
}

/// Heroface81: the front view of a figure's face, a CPU picture over the posed model
/// (orthographic, the figure looking along +x with y up), unlit - the paint and what covers
/// what, which the window's light only scales. Per pixel: the colour and what it shows
/// (`None` a shipped triangle, else the head part's kind).
struct Front {
    size: usize,
    rgb: Vec<[f32; 3]>,
    kind: Vec<Option<Option<HeadPartKind>>>,
    /// The picture's frame: centre (z, y) and half extent (metres).
    frame: (f32, f32, f32),
}

impl Front {
    fn at(&self, p: V3) -> (f32, f32) {
        let (cz, cy, half) = self.frame;
        (
            ((p[2] - cz) / half * 0.5 + 0.5) * self.size as f32,
            ((cy - p[1]) / half * 0.5 + 0.5) * self.size as f32,
        )
    }
}

/// The most forehead-band pixels (480-pixel front view) whose paint differs from the shipped
/// face's by more than 0.2 in brightness (heroface81; measured below).
const HAIRLINE_PX: usize = 120;
/// The most dark pixels in the lips' box at rest, as a share of the shipped face's (heroface81:
/// round26b's red ponytail 1.55, this fitter's 1.2).
const MOUTH_DARK: f64 = 1.35;

fn lum3(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// The front view of `pose`; `bake` draws the head's textures from the asset as shipped (the
/// bake) instead of the model's (repainted at load).
fn front_view(
    model: &FigureModel,
    head: &sf_render::face_head::FaceHead,
    pose: &[Vertex],
    frame: (f32, f32, f32),
    size: usize,
    bake: bool,
) -> Front {
    let textures: Vec<Option<(u32, u32, Vec<u8>)>> = model
        .textures
        .iter()
        .map(|t| {
            if bake && t.name.starts_with(sf_render::face_head::TEXTURE_PREFIX) {
                let index: usize = t.name.rsplit(':').next()?.parse().ok()?;
                let (w, h, px) = head.input.as_ref()?.textures.get(index)?.clone();
                return Some((w, h, px));
            }
            t.texels().ok().map(|x| (t.width, t.height, x.into_owned()))
        })
        .collect();
    let mut out = Front {
        size,
        rgb: vec![[0.0; 3]; size * size],
        kind: vec![None; size * size],
        frame,
    };
    let mut depth = vec![f32::MAX; size * size];
    for s in &model.mesh.submeshes {
        let mat = &model.materials[s.material];
        let kind = head
            .part_materials
            .iter()
            .find(|(m, _)| *m == s.material)
            .map(|(_, k)| *k);
        if kind == Some(HeadPartKind::Cornea) {
            continue;
        }
        let tex = mat.texture.and_then(|t| textures[t].as_ref());
        for t in model.mesh.indices[s.first_index..s.first_index + s.index_count]
            .as_chunks::<3>()
            .0
        {
            let v = t.map(|i| pose[i as usize]);
            let p = v.map(|v| {
                let (x, y) = out.at(v.position);
                (x, y, -v.position[0])
            });
            let area =
                (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[2].0 - p[0].0) * (p[1].1 - p[0].1);
            if area.abs() < 1e-9 {
                continue;
            }
            let lo_x = p
                .iter()
                .map(|q| q.0)
                .fold(f32::MAX, f32::min)
                .floor()
                .max(0.0) as usize;
            let hi_x = (p
                .iter()
                .map(|q| q.0)
                .fold(f32::MIN, f32::max)
                .ceil()
                .max(0.0) as usize)
                .min(size - 1);
            let lo_y = p
                .iter()
                .map(|q| q.1)
                .fold(f32::MAX, f32::min)
                .floor()
                .max(0.0) as usize;
            let hi_y = (p
                .iter()
                .map(|q| q.1)
                .fold(f32::MIN, f32::max)
                .ceil()
                .max(0.0) as usize)
                .min(size - 1);
            for y in lo_y..=hi_y {
                for x in lo_x..=hi_x {
                    let (qx, qy) = (x as f32 + 0.5, y as f32 + 0.5);
                    let w0 = ((p[1].0 - qx) * (p[2].1 - qy) - (p[2].0 - qx) * (p[1].1 - qy)) / area;
                    let w1 = ((p[2].0 - qx) * (p[0].1 - qy) - (p[0].0 - qx) * (p[2].1 - qy)) / area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                        continue;
                    }
                    let z = w0 * p[0].2 + w1 * p[1].2 + w2 * p[2].2;
                    let o = y * size + x;
                    if z >= depth[o] {
                        continue;
                    }
                    let uv = [0, 1].map(|k| w0 * v[0].uv[k] + w1 * v[1].uv[k] + w2 * v[2].uv[k]);
                    let mut c = mat.base_color;
                    if let Some((tw, th, px)) = tex {
                        let u = ((uv[0] * mat.uv_scale[0]).rem_euclid(1.0) * *tw as f32) as u32;
                        let vv = ((uv[1] * mat.uv_scale[1]).rem_euclid(1.0) * *th as f32) as u32;
                        let i = ((vv.min(th - 1) * tw + u.min(tw - 1)) * 4) as usize;
                        for k in 0..4 {
                            c[k] *= f32::from(px[i + k]) / 255.0;
                        }
                    }
                    if mat.blend.alpha_tested() && c[3] < 0.5 {
                        continue;
                    }
                    depth[o] = z;
                    out.rgb[o] = [c[0], c[1], c[2]];
                    out.kind[o] = Some(kind);
                }
            }
        }
    }
    out
}

/// What the player sees at rest, per default avatar, in a front view of the face (heroface81;
/// lead's comparison 2026-12-14: the male's hairline torn with forehead skin over the fringe,
/// the female's eyes grey in dark rings and her mouth parted). Each measure compares the
/// modelled head at rest with the shipped face in the same picture:
///
/// 1. **Hairline** (both): the forehead band's pixels (from the skin's top halfway down to the
///    eyes) where the head's skin shows paint more than 0.2 brighter or darker than the shipped
///    face there - hair painted on the forehead drawn as skin. The default male: 395 with the
///    asset's bake (the picture before the repaint), 71 repainted ([`HAIRLINE_PX`]); the female
///    5 and 4.
/// 2. **Eye corners** (both): shipped triangles drawn between the eyes' inner corners, in the
///    rows the eyes show in (the painted eye's corner fragments the strand clause kept drawn
///    before heroface81: visible as grey patches beside both modelled eyes in the CPU pictures
///    of `examples/face_look`; the unit test `the_head_at_rest_takes_the_shipped_shape_away_
///    from_its_openings` holds the rule): male 24 (the nose bridge's own drawn slivers), female 0.
/// 3. **Lid paint** (female): the lower lid band under each eye against the shipped face there,
///    brightness ratio and hue - a guard: round26b's asset 1.05 and 0.030, avatarface80's lift
///    with the eyes 5 mm high 1.29 and 0.030, the eyes on the paint (heroface81) 1.13 and 0.016.
///    The window's rings were the painted socket under eyes placed too high (FACE-02-52).
/// 4. **Iris paint** (female): the drawn iris's brightness against the painted iris's in the
///    same unlit picture - a guard: round26b 1.18, the eyes on the paint 0.71 (the painted iris
///    now inside the measured boxes whole).
/// 5. **Mouth** (female): dark pixels (under 0.6 of the lips' median) in the lips' box at rest
///    against the shipped face's: round26b's asset 1.55x, this fitter 1.12x ([`MOUTH_DARK`]).
#[test]
fn the_default_avatars_front_view_at_rest_is_the_shipped_face() {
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
    art.set_curated_textures(Some(gamedata.clone()));
    sf_render::hd_models::set_gamedata_dir(gamedata.clone());
    install_provider();
    let size = 480usize;
    for female in [false, true] {
        let recipe = art.dress(&hero(), HeroLook { head: 1, female }).unwrap();
        let model = sf_render::face_head::with_heads(|| FigureModel::load(&art, &recipe)).unwrap();
        let Some(head) = model.face_head().cloned() else {
            eprintln!("skipped: no head asset for {}", model.name);
            continue;
        };
        let zeros = vec![0.0f32; sf_face::synth::N_SHAPES];
        let plain = model.pose(None, 0.0, 0.0);
        let rest = model.pose_face(None, 0.0, 0.0, &zeros);
        // The frame: the head's face skin, its box in (z, y).
        let parts_of = |k: HeadPartKind| -> Vec<u32> {
            let mut v: Vec<u32> = model
                .mesh
                .submeshes
                .iter()
                .filter(|s| {
                    head.part_materials
                        .iter()
                        .any(|(m, kk)| *m == s.material && *kk == k)
                })
                .flat_map(|s| {
                    model.mesh.indices[s.first_index..s.first_index + s.index_count].to_vec()
                })
                .collect();
            v.sort_unstable();
            v.dedup();
            v
        };
        let skin_v = parts_of(HeadPartKind::Skin);
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for v in &skin_v {
            for k in 0..3 {
                lo[k] = lo[k].min(rest[*v as usize].position[k]);
                hi[k] = hi[k].max(rest[*v as usize].position[k]);
            }
        }
        let frame = (
            (lo[2] + hi[2]) / 2.0,
            (lo[1] + hi[1]) / 2.0,
            (hi[2] - lo[2]).max(hi[1] - lo[1]) / 2.0 * 1.05,
        );
        let shipped = front_view(&model, &head, &plain, frame, size, false);
        let headed = front_view(&model, &head, &rest, frame, size, false);
        let baked = front_view(&model, &head, &rest, frame, size, true);
        if let Some(dir) = std::env::var_os("FACE_FRONT_DUMP") {
            // The three pictures side by side, and the head-part map (PPM, a tool's output).
            let mut bytes = format!("P6 {} {} 255\n", size * 4, size).into_bytes();
            for y in 0..size {
                for f in [&shipped, &baked, &headed] {
                    for x in 0..size {
                        bytes
                            .extend(f.rgb[y * size + x].map(|c| (c.clamp(0.0, 1.0) * 255.0) as u8));
                    }
                }
                for x in 0..size {
                    bytes.extend(match headed.kind[y * size + x] {
                        None => [0, 0, 0],
                        Some(None) => [128, 128, 128],
                        Some(Some(HeadPartKind::Skin)) => [230, 180, 140],
                        Some(Some(HeadPartKind::Eye)) => [0, 200, 0],
                        Some(Some(_)) => [200, 0, 0],
                    });
                }
            }
            let name = if female { "female" } else { "male" };
            std::fs::write(PathBuf::from(dir).join(format!("{name}.ppm")), bytes).unwrap();
        }
        // The eyes' and the mouth's boxes in the picture.
        let boxed = |vs: &[u32]| {
            let (mut a, mut b) = ([f32::MAX; 2], [f32::MIN; 2]);
            for v in vs {
                let (x, y) = headed.at(rest[*v as usize].position);
                a = [a[0].min(x), a[1].min(y)];
                b = [b[0].max(x), b[1].max(y)];
            }
            (a, b)
        };
        // The eyes as seen: the boxes of the pixels the eye parts show, left and right.
        let eye_px: Vec<(usize, usize)> = (0..size * size)
            .filter(|o| headed.kind[*o] == Some(Some(HeadPartKind::Eye)))
            .map(|o| (o % size, o / size))
            .collect();
        assert!(!eye_px.is_empty(), "{}: no eye shows", model.name);
        let eye_mid = eye_px.iter().map(|p| p.0).sum::<usize>() as f32 / eye_px.len() as f32;
        let box_of = |side: bool| {
            let (mut a, mut b) = ([f32::MAX; 2], [f32::MIN; 2]);
            for (x, y) in eye_px.iter().filter(|p| (p.0 as f32 >= eye_mid) == side) {
                let (x, y) = (*x as f32, *y as f32);
                a = [a[0].min(x), a[1].min(y)];
                b = [b[0].max(x + 1.0), b[1].max(y + 1.0)];
            }
            (a, b)
        };
        let (l_lo, l_hi) = box_of(false);
        let (r_lo, r_hi) = box_of(true);
        let eyes_lo = [l_lo[0].min(r_lo[0]), l_lo[1].min(r_lo[1])];
        let eyes_hi = [l_hi[0].max(r_hi[0]), l_hi[1].max(r_hi[1])];
        let is_skin = |f: &Front, o: usize| f.kind[o] == Some(Some(HeadPartKind::Skin));
        let px = |x: f32, y: f32| {
            (y.max(0.0) as usize).min(size - 1) * size + (x.max(0.0) as usize).min(size - 1)
        };
        // 1. Hairline: the band from the skin's top to halfway down to the eyes.
        let (top, _) = boxed(&skin_v);
        let band_bottom = top[1] + (eyes_lo[1] - top[1]) * 0.5;
        let differs = |f: &Front| {
            let mut off = 0usize;
            for y in top[1] as usize..band_bottom as usize {
                for x in 0..size {
                    let o = y * size + x;
                    if is_skin(f, o) && (lum3(f.rgb[o]) - lum3(shipped.rgb[o])).abs() > 0.2 {
                        off += 1;
                    }
                }
            }
            off
        };
        let (hair_bake, hair_now) = (differs(&baked), differs(&headed));
        // 2. Eye corners: shipped triangles between the eyes' inner corners, eye rows.
        let corner_px = (l_hi[0] as usize..r_lo[0] as usize)
            .flat_map(|x| (eyes_lo[1] as usize..eyes_hi[1] as usize).map(move |y| y * size + x))
            .filter(|o| headed.kind[*o] == Some(None))
            .count();
        eprintln!(
            "{}: forehead band pixels of other paint than the shipped face: {hair_bake} with the asset's bake, {hair_now} repainted; shipped pixels between the eyes {corner_px}",
            model.name
        );
        assert!(
            hair_now <= HAIRLINE_PX,
            "{}: {hair_now} forehead pixels show other paint than the shipped face (hair drawn as skin)",
            model.name
        );
        assert!(
            corner_px <= 40,
            "{}: {corner_px} shipped pixels drawn between the eyes (painted eye corners)",
            model.name
        );
        if !female {
            continue;
        }
        // 3. The lower lid band: under each eye, from its box's bottom 0.6 of its height down.
        let ring = |f: &Front| {
            let (mut sum, mut n) = ([0.0f32; 3], 0usize);
            for (lo, hi) in [(l_lo, l_hi), (r_lo, r_hi)] {
                let h = hi[1] - lo[1];
                for y in hi[1] as usize..(hi[1] + 0.6 * h) as usize {
                    for x in lo[0] as usize..hi[0] as usize {
                        let o = px(x as f32, y as f32);
                        for (s, c) in sum.iter_mut().zip(f.rgb[o]) {
                            *s += c;
                        }
                        n += 1;
                    }
                }
            }
            sum.map(|s| s / n.max(1) as f32)
        };
        let chroma = |c: [f32; 3]| {
            let s = (c[0] + c[1] + c[2]).max(1e-4);
            [c[0] / s, c[1] / s, c[2] / s]
        };
        let (lid, paint) = (ring(&headed), ring(&shipped));
        let lid_ratio = lum3(lid) / lum3(paint).max(1e-4);
        let (a, b) = (chroma(lid), chroma(paint));
        let lid_hue =
            ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
        // 4. The iris: the eye part's pixels that are neither white nor pupil, against the
        // shipped face's non-skin, non-white, non-black pixels in the same boxes.
        let skin_hue = chroma(paint);
        let iris_of = |f: &Front, drawn: bool| {
            let (mut sum, mut n) = (0.0f32, 0usize);
            for (lo, hi) in [(l_lo, l_hi), (r_lo, r_hi)] {
                for y in lo[1] as usize..hi[1] as usize {
                    for x in lo[0] as usize..hi[0] as usize {
                        let o = px(x as f32, y as f32);
                        let c = f.rgb[o];
                        let l = lum3(c);
                        let h = chroma(c);
                        let off_skin =
                            ((h[0] - skin_hue[0]).powi(2) + (h[2] - skin_hue[2]).powi(2)).sqrt()
                                > 0.06;
                        let iris = l > 0.1
                            && l < 0.6
                            && (!drawn || f.kind[o] == Some(Some(HeadPartKind::Eye)))
                            && off_skin;
                        if iris {
                            sum += l;
                            n += 1;
                        }
                    }
                }
            }
            sum / n.max(1) as f32
        };
        let iris_ratio = iris_of(&headed, true) / iris_of(&shipped, false).max(1e-4);
        // 5. The mouth: dark pixels in the lips' box.
        let (m_lo, m_hi) = boxed(&parts_of(HeadPartKind::Mouth));
        let dark = |f: &Front| {
            let mut ls: Vec<f32> = Vec::new();
            for y in m_lo[1] as usize..m_hi[1] as usize {
                for x in m_lo[0] as usize..m_hi[0] as usize {
                    ls.push(lum3(f.rgb[px(x as f32, y as f32)]));
                }
            }
            let mut sorted = ls.clone();
            sorted.sort_by(f32::total_cmp);
            let median = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
            ls.iter().filter(|l| **l < 0.6 * median).count()
        };
        let mouth_ratio = dark(&headed) as f64 / dark(&shipped).max(1) as f64;
        eprintln!(
            "{}: lower lid band brightness {lid_ratio:.2} of the shipped face's, hue distance {lid_hue:.3}; iris brightness {iris_ratio:.2} of the painted iris's; dark mouth pixels {mouth_ratio:.2}x the shipped face's",
            model.name
        );
        assert!(
            (0.85..=1.35).contains(&lid_ratio) && lid_hue <= 0.04,
            "the lower lids' paint differs from the shipped face's: brightness {lid_ratio:.2}, hue distance {lid_hue:.3}"
        );
        assert!(
            iris_ratio >= 0.6,
            "the iris paint draws at {iris_ratio:.2} of the painted iris's brightness"
        );
        assert!(
            mouth_ratio <= MOUTH_DARK,
            "the mouth reads parted: {mouth_ratio:.2}x the shipped face's dark pixels"
        );
    }
}

/// The heads whose eye placement the window review checks (heroface81): the two default avatars
/// and three other female heroes as controls.
const EYE_HEADS: [(bool, u16); 6] = [
    (false, 1),
    (true, 1),
    (true, 2),
    (true, 3),
    (true, 4),
    (false, 21),
];
/// The drawn iris against the painted one in the unlit front view (heroface81): at most this
/// chroma distance (normalised rgb) ...
const IRIS_HUE_TOLERANCE: f32 = 0.05;
/// ... and a brightness ratio within this band.
const IRIS_BRIGHTNESS: (f32, f32) = (0.75, 1.35);
/// Heads whose iris height is pinned past [`EYE_HEIGHT_TOLERANCE`] (the pin in millimetres). The
/// red ponytail's painted left iris is read among the green texels of her lash line: her modelled
/// opening stands 0.3 mm from the painted whites there and the right iris 0.4 mm from its paint
/// (lane face166). Darius's head (`old_white`), pinned at 3.5 mm before, is within 0.9 mm.
const HEIGHT_PINNED: [(&str, f32); 1] = [("figure_hero_female_head_red_ponytail", 3.5)];
/// Eyes the iris colour check leaves out, each an open item with its reason (heroface81):
/// (stem suffix, side or "" for both, why).
const IRIS_PINNED: [(&str, &str, &str); 4] = [
    (
        "figure_hero_male_head_beard_brown",
        "",
        "the painted eye is a 9 mm slit with a near-black iris a few texels wide: the paint under the drawn iris disc is mostly lid paint (measured 0.51-0.57 brightness, the drawn iris is the read's near-black); in the window both read dark",
    ),
    (
        "figure_hero_female_head_brown_longpigtail",
        "right",
        "the eye read differs between the eyes (left (109, 74, 73) drawn and on the paint, right (72, 32, 22)): yepaint::read_pair takes each eye's own read - not this lane's heads",
    ),
    (
        "figure_hero_female_head_blondlonghair",
        "right",
        "the lash line lies over the top of the drawn iris and darkens the paint under it (1.43; the left eye 1.22, the same colour drawn in both; looked at, lane face166)",
    ),
    (
        "figure_hero_male_head_old_white",
        "left",
        "as blondlonghair's right eye (1.44; the right eye 1.14)",
    ),
];
/// The largest vertical offset between the modelled eye's iris centre and the painted iris
/// centre in the front view at rest (metres; ours, heroface81): a quarter of a painted eye's
/// height (the default male's painted eye is about 9 mm tall).
const EYE_HEIGHT_TOLERANCE: f32 = 0.0025;

/// One eye's measures: [opening, iris, white, painted iris] rows, the drawn and the painted
/// iris colour, [width, height] of the modelled and the painted opening (pixels).
type EyeMeasure = ([f32; 4], [f32; 3], [f32; 3], [f32; 4]);

/// Per eye (left, right in the picture): the modelled eye's opening and iris centre heights and
/// the painted eye's (its whites' centre and its iris centre), in picture rows; `None` where the
/// paint shows no white.
fn eye_heights(shipped: &Front, headed: &Front) -> Vec<Option<EyeMeasure>> {
    let size = headed.size;
    let eye: Vec<(usize, usize)> = (0..size * size)
        .filter(|o| headed.kind[*o] == Some(Some(HeadPartKind::Eye)))
        .map(|o| (o % size, o / size))
        .collect();
    if eye.is_empty() {
        return Vec::new();
    }
    let mid = eye.iter().map(|p| p.0).sum::<usize>() as f32 / eye.len() as f32;
    let sat = |c: [f32; 3]| {
        let hi = c[0].max(c[1]).max(c[2]);
        let lo = c[0].min(c[1]).min(c[2]);
        if hi <= 1e-4 {
            0.0
        } else {
            (hi - lo) / hi
        }
    };
    let mean_y = |ps: &[(usize, usize)]| -> Option<f32> {
        (!ps.is_empty()).then(|| ps.iter().map(|p| p.1 as f32 + 0.5).sum::<f32>() / ps.len() as f32)
    };
    [false, true]
        .into_iter()
        .map(|right| {
            let own: Vec<(usize, usize)> = eye
                .iter()
                .copied()
                .filter(|p| (p.0 as f32 >= mid) == right)
                .collect();
            let x0 = own.iter().map(|p| p.0).min()?;
            let x1 = own.iter().map(|p| p.0).max()?;
            let opening = mean_y(&own)?;
            // The drawn iris and pupil: the eye's pixels darker than its white.
            let dark: Vec<(usize, usize)> = own
                .iter()
                .copied()
                .filter(|p| lum3(headed.rgb[p.1 * size + p.0]) < 0.4)
                .collect();
            let iris = mean_y(&dark)?;
            // The painted eye round it, in a window of the eye's columns and 0.45 of its width
            // up and down from the modelled opening (the brows lie further up): its whites
            // (bright, little colour) and its dark paint (iris, pupil, lash line), the latter
            // measured alike in both pictures.
            let w = (x1 - x0) as f32;
            let xs =
                (x0 as f32 - 0.1 * w).max(0.0) as usize..((x1 as f32 + 0.1 * w) as usize).min(size);
            let ys =
                (opening - 0.45 * w).max(0.0) as usize..((opening + 0.45 * w) as usize).min(size);
            let pick = |f: &Front, keep: &dyn Fn([f32; 3]) -> bool| -> Vec<(usize, usize)> {
                let mut out = Vec::new();
                for y in ys.clone() {
                    for x in xs.clone() {
                        if keep(f.rgb[y * size + x]) {
                            out.push((x, y));
                        }
                    }
                }
                out
            };
            let white = mean_y(&pick(shipped, &|c| lum3(c) > 0.55 && sat(c) < 0.25))?;
            // The painted iris: paint off the skin's colour (the window's median chroma) at
            // an iris's brightness - neither the white nor the lash line and pupil.
            let chroma = |c: [f32; 3]| {
                let s = (c[0] + c[1] + c[2]).max(1e-4);
                [c[0] / s, c[1] / s, c[2] / s]
            };
            let mut reds: Vec<f32> = pick(shipped, &|_| true)
                .iter()
                .map(|p| chroma(shipped.rgb[p.1 * size + p.0])[0])
                .collect();
            reds.sort_by(f32::total_cmp);
            let mut blues: Vec<f32> = pick(shipped, &|_| true)
                .iter()
                .map(|p| chroma(shipped.rgb[p.1 * size + p.0])[2])
                .collect();
            blues.sort_by(f32::total_cmp);
            let skin = [
                reds.get(reds.len() / 2).copied().unwrap_or(0.4),
                blues.get(blues.len() / 2).copied().unwrap_or(0.25),
            ];
            let painted_px = pick(shipped, &|c| {
                let h = chroma(c);
                let l = lum3(c);
                (0.12..0.6).contains(&l) && h[0] < skin[0] - 0.05 && h[2] > skin[1] - 0.06
            });
            let painted_iris = mean_y(&painted_px).unwrap_or(white);
            // The colours (heroface81, second follow-up): the drawn iris without its pupil and
            // white, the painted iris pixels.
            let mean_rgb = |f: &Front, ps: &[(usize, usize)]| {
                let n = ps.len().max(1) as f32;
                [0, 1, 2].map(|k| ps.iter().map(|p| f.rgb[p.1 * size + p.0][k]).sum::<f32>() / n)
            };
            let drawn: Vec<(usize, usize)> = own
                .iter()
                .copied()
                .filter(|p| (0.08..0.4).contains(&lum3(headed.rgb[p.1 * size + p.0])))
                .collect();
            // The openings' extents (width, height in pixels): the modelled eye's shown pixels,
            // the painted eye's whites and iris together.
            let extent = |ps: &[(usize, usize)]| {
                let w = ps.iter().map(|p| p.0).max().unwrap_or(0) as f32
                    - ps.iter().map(|p| p.0).min().unwrap_or(0) as f32
                    + 1.0;
                let h = ps.iter().map(|p| p.1).max().unwrap_or(0) as f32
                    - ps.iter().map(|p| p.1).min().unwrap_or(0) as f32
                    + 1.0;
                (w, h)
            };
            let mut paint_eye = pick(shipped, &|c| lum3(c) > 0.55 && sat(c) < 0.25);
            paint_eye.extend(painted_px.iter().copied());
            let (mw, mh) = extent(&own);
            let (pw, ph) = extent(&paint_eye);
            Some((
                [opening, iris, white, painted_iris],
                mean_rgb(headed, &drawn),
                // The paint under the drawn iris: the shipped picture at the drawn iris's own
                // pixels (the eyes coincide within the height test's tolerance), its white and
                // its darkest paint (pupil, lash line) left out.
                mean_rgb(
                    shipped,
                    &drawn
                        .iter()
                        .copied()
                        .filter(|p| {
                            let c = shipped.rgb[p.1 * size + p.0];
                            let h = chroma(c);
                            // Not the lid's skin round a painted eye smaller than the drawn iris.
                            let skin_like = (h[0] - skin[0]).abs() < 0.03
                                && (h[2] - skin[1]).abs() < 0.03
                                && lum3(c) > 0.25;
                            (0.05..0.55).contains(&lum3(c))
                                && !(lum3(c) > 0.45 && sat(c) < 0.25)
                                && !skin_like
                        })
                        .collect::<Vec<_>>(),
                ),
                [mw, mh, pw, ph],
            ))
        })
        .collect()
}

/// Heroface81 (owner 2026-12-14: "Placement of female ponytail eyes is too high"): in the front
/// view at rest, each listed hero head's modelled iris centre lies within
/// [`EYE_HEIGHT_TOLERANCE`] of the painted iris centre, vertically.
#[test]
fn the_hero_heads_modelled_eyes_sit_on_the_painted_eyes() {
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
    art.set_curated_textures(Some(gamedata.clone()));
    sf_render::hd_models::set_gamedata_dir(gamedata.clone());
    install_provider();
    let size = 640usize;
    let mut worst: Vec<String> = Vec::new();
    for (female, head_no) in EYE_HEADS {
        let recipe = art
            .dress(
                &hero(),
                HeroLook {
                    head: head_no,
                    female,
                },
            )
            .unwrap();
        let model = sf_render::face_head::with_heads(|| FigureModel::load(&art, &recipe)).unwrap();
        let Some(head) = model.face_head().cloned() else {
            eprintln!("{}: no head asset", model.name);
            continue;
        };
        let zeros = vec![0.0f32; sf_face::synth::N_SHAPES];
        let plain = model.pose(None, 0.0, 0.0);
        let rest = model.pose_face(None, 0.0, 0.0, &zeros);
        // The frame: the eyes and a head width round them.
        let eyes: Vec<V3> = model
            .mesh
            .submeshes
            .iter()
            .filter(|s| {
                head.part_materials
                    .iter()
                    .any(|(m, k)| *m == s.material && *k == HeadPartKind::Eye)
            })
            .flat_map(|s| model.mesh.indices[s.first_index..s.first_index + s.index_count].to_vec())
            .map(|v| rest[v as usize].position)
            .collect();
        let n = eyes.len().max(1) as f32;
        let c = [0, 1, 2].map(|k| eyes.iter().map(|p| p[k]).sum::<f32>() / n);
        let frame = (c[2], c[1], 0.06);
        let shipped = front_view(&model, &head, &plain, frame, size, false);
        let headed = front_view(&model, &head, &rest, frame, size, false);
        let mm = frame.2 * 2.0 / size as f32 * 1000.0;
        let heights = eye_heights(&shipped, &headed);
        if let Some(dir) = std::env::var_os("FACE_FRONT_DUMP") {
            // Shipped | modelled, with the measured rows marked (red: painted iris, green:
            // modelled iris), as PPM (a tool's output).
            let mut bytes = format!("P6 {} {} 255\n", size * 2, size).into_bytes();
            let marks: Vec<(usize, [u8; 3])> = heights
                .iter()
                .flatten()
                .flat_map(|(h, ..)| [(h[3] as usize, [255, 0, 0]), (h[1] as usize, [0, 255, 0])])
                .collect();
            for y in 0..size {
                for f in [&shipped, &headed] {
                    for x in 0..size {
                        let px = match marks.iter().find(|(r, _)| *r == y) {
                            Some((_, c)) if x % 4 == 0 => *c,
                            _ => f.rgb[y * size + x].map(|c| (c.clamp(0.0, 1.0) * 255.0) as u8),
                        };
                        bytes.extend(px);
                    }
                }
            }
            let name = model.name.rsplit('+').next().unwrap_or("head").to_string();
            std::fs::write(PathBuf::from(dir).join(format!("eyes_{name}.ppm")), bytes).unwrap();
        }
        for (side, h) in ["left", "right"].iter().zip(&heights) {
            let Some(([opening, iris, white, painted], drawn, paint, [mw, mh, pw, ph])) = h else {
                eprintln!("{} {side}: no painted white found", model.name);
                continue;
            };
            // The iris colour (heroface81, second follow-up): chroma distance and brightness
            // ratio of the drawn iris against the painted one.
            let chroma = |c: &[f32; 3]| {
                let s = (c[0] + c[1] + c[2]).max(1e-4);
                [c[0] / s, c[1] / s, c[2] / s]
            };
            let (a, b) = (chroma(drawn), chroma(paint));
            let hue =
                ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
            let bright = lum3(*drawn) / lum3(*paint).max(1e-4);
            eprintln!(
                "{} {side}: iris drawn {:?} painted {:?}: chroma distance {hue:.3}, brightness {bright:.2}; opening {:.1} x {:.1} mm, painted eye {:.1} x {:.1} mm",
                model.name,
                drawn.map(|c| (c * 255.0).round() as i32),
                paint.map(|c| (c * 255.0).round() as i32),
                mw * mm,
                mh * mm,
                pw * mm,
                ph * mm
            );
            let pinned = IRIS_PINNED
                .iter()
                .any(|(stem, s, _)| model.name.ends_with(stem) && (s.is_empty() || s == side));
            if !pinned
                && (hue > IRIS_HUE_TOLERANCE
                    || !(IRIS_BRIGHTNESS.0..=IRIS_BRIGHTNESS.1).contains(&bright))
            {
                worst.push(format!(
                    "{} {side} iris hue {hue:.3} brightness {bright:.2}",
                    model.name
                ));
            }
            // Rows grow downwards: positive is "the modelled eye sits higher".
            let iris_off = (painted - iris) * mm;
            let opening_off = (white - opening) * mm;
            eprintln!(
                "{} {side}: modelled iris {:.1} mm above the painted iris ({:.3} hw); modelled opening {:.1} mm above the painted whites' centre",
                model.name,
                iris_off,
                iris_off / 1000.0 / sf_render::face_head::HEAD_WIDTH_M,
                opening_off
            );
            let height_pin = HEIGHT_PINNED
                .iter()
                .find(|(stem, _)| model.name.ends_with(stem))
                .map_or(EYE_HEIGHT_TOLERANCE, |(_, mm)| *mm / 1000.0);
            if iris_off.abs() / 1000.0 > height_pin {
                worst.push(format!("{} {side} {iris_off:.1} mm", model.name));
            }
        }
    }
    assert!(
        worst.is_empty(),
        "modelled irises off the painted ones vertically: {worst:?}"
    );
}

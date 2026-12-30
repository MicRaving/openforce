// SPDX-License-Identifier: GPL-3.0-or-later
//! The neck seam of a talking figure with a face head (FACE-02, face2-small r56).
//!
//! A face head is appended to the figure's skinned host ([`sf_render::face_head`]). Its neck rim
//! is where the head meets the host's visible surface; through the talk movie the rim must stay
//! on that surface, or the head lifts off the shoulders. The test poses the hero through its
//! talk clip at [`FRAMES`] evenly spaced times across one cycle and measures, per frame, the gap
//! from the rim to the nearest visible host triangle: mean and max, bound [`BOUND_M`] (2 mm).
//!
//! Definitions (ours): the rim is the head's border vertices (edges used by one head triangle,
//! after the copies two head parts keep where they meet are welded by bind position) lying
//! within [`SEAM_REST_M`] of the visible host at the bind pose. The visible host is every
//! triangle outside the head's vertex range that the pose does not collapse. Without the weld,
//! the joins between the exporter's parts (skin, strip, host patch) counted as rim (FACE-02-19).
//! The openings' own rims (the lid and lip borders, within [`OPENING_REACH_M`] of an eye,
//! teeth or mouth vertex) are not the seam: they face the eyeballs and the teeth, not the
//! host surface, and a hair strand drawn over the brow puts them within the bound's reach
//! of visible host at rest with the strand's own height (2-5 mm) as their measured gap -
//! not an opening in the seam (avatarface80, measured at the bald hero's brow: 4.97 mm,
//! the strand's signed height over the lid skin, with the strand drawn correctly).
//!
//! Skips without `SPELLFORCE_INSTALL`, or without the head asset (`OPENFORCE_HEAD_DIR`, else the
//! curated game folder: `OPENFORCE_GAMEDATA` or the shard's own conversion, never the per-user
//! cache).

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
use sf_render::figure_anim::ClipKind;
use sf_render::math::Mat4;
use sf_render::scene::Vertex;
use sf_render::{Art, FigureModel, HeroLook};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

const HOST: &str = "figure_hero_male_head_bald";
/// Poses per talk cycle.
const FRAMES: usize = 30;
/// The bound, metres: the model's units (the hero stands about 1.95 high).
const BOUND_M: f32 = 0.002;
/// A border vertex is part of the rim when it lies this close to the host at the bind pose.
const SEAM_REST_M: f32 = 0.005;
/// A border vertex this close to an eye, teeth or mouth vertex is an opening's rim (a lid
/// or lip border), not the seam rim (metres; avatarface80).
const OPENING_REACH_M: f32 = 0.006;
/// Head vertices of different parts closer than this at the bind pose are one vertex (the
/// copies an exporter writes where two of its parts meet), metres.
const WELD_M: f64 = 1e-5;

type V3 = [f32; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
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

fn length(a: V3) -> f32 {
    dot(a, a).sqrt()
}

/// The closest point of triangle `abc` to `p` (Ericson, Real-Time Collision Detection 5.1.5).
fn closest_on_triangle(p: V3, a: V3, b: V3, c: V3) -> V3 {
    let ab = sub(b, a);
    let ac = sub(c, a);
    let ap = sub(p, a);
    let d1 = dot(ab, ap);
    let d2 = dot(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = sub(p, b);
    let d3 = dot(ab, bp);
    let d4 = dot(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return add(a, scale(ab, d1 / (d1 - d3)));
    }
    let cp = sub(p, c);
    let d5 = dot(ab, cp);
    let d6 = dot(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return add(a, scale(ac, d2 / (d2 - d6)));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return add(b, scale(sub(c, b), (d4 - d3) / ((d4 - d3) + (d5 - d6))));
    }
    let denom = 1.0 / (va + vb + vc);
    add(a, add(scale(ab, vb * denom), scale(ac, vc * denom)))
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
/// serves it like a loose `faces/heads/`. The per-user cache is never read, and no lane's target
/// folder is guessed at (owner row 2026-11-25: a test routine works in its shard).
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

/// The triangles of `indices` outside `head` whose corners the pose `p` does not collapse, as
/// corner positions.
fn visible_host(indices: &[u32], p: &[Vertex], head: std::ops::Range<u32>) -> Vec<[V3; 3]> {
    let mut out = Vec::new();
    for t in indices.as_chunks::<3>().0 {
        if t.iter().any(|i| head.contains(i)) {
            continue;
        }
        let a = p[t[0] as usize].position;
        let b = p[t[1] as usize].position;
        let c = p[t[2] as usize].position;
        if length(cross(sub(b, a), sub(c, a))) > 1e-12 {
            out.push([a, b, c]);
        }
    }
    out
}

/// The distance from `p` to the nearest of `tris`, with a box test per triangle.
fn nearest(p: V3, tris: &[([V3; 2], [V3; 3])]) -> f32 {
    let mut best = f32::INFINITY;
    for (bounds, [a, b, c]) in tris {
        let dx = (bounds[0][0] - p[0]).max(p[0] - bounds[1][0]).max(0.0);
        let dy = (bounds[0][1] - p[1]).max(p[1] - bounds[1][1]).max(0.0);
        let dz = (bounds[0][2] - p[2]).max(p[2] - bounds[1][2]).max(0.0);
        if dx * dx + dy * dy + dz * dz >= best * best {
            continue;
        }
        let q = closest_on_triangle(p, *a, *b, *c);
        best = best.min(length(sub(p, q)));
    }
    best
}

/// The visible host triangles with their boxes, ready for [`nearest`].
fn with_boxes(tris: Vec<[V3; 3]>) -> Vec<([V3; 2], [V3; 3])> {
    tris.into_iter()
        .map(|t| {
            let lo = [0, 1, 2].map(|k| t[0][k].min(t[1][k]).min(t[2][k]));
            let hi = [0, 1, 2].map(|k| t[0][k].max(t[1][k]).max(t[2][k]));
            ([lo, hi], t)
        })
        .collect()
}

/// A close-up of the neck seam for review (written only when `FACE_SEAM_PICTURES` names a
/// folder): three views around the rim (azimuth 0, 120, 240 degrees about the pose's up axis y,
/// a little from below) and a 2 cm close-up looking in at the rim vertex with the largest gap;
/// orthographic, z-buffered; the visible host blue-grey, the head skin-toned, each rim vertex a
/// dot coloured by its gap (green < 0.5 mm, yellow < 1 mm, red from 1 mm).
fn seam_picture(
    path: &std::path::Path,
    pose: &[Vertex],
    indices: &[u32],
    head: std::ops::Range<u32>,
    rim: &[(u32, f32)],
    submesh_starts: &[usize],
) {
    const SIDE: usize = 512;
    let n = rim.len().max(1) as f32;
    let centre = rim.iter().fold([0.0f32; 3], |a, (v, _)| {
        add(a, scale(pose[*v as usize].position, 1.0 / n))
    });
    let reach = rim
        .iter()
        .map(|(v, _)| length(sub(pose[*v as usize].position, centre)))
        .fold(0.0f32, f32::max)
        * 1.3;
    const PANELS: usize = 4;
    let (worst, worst_normal) = rim
        .iter()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map_or((centre, [0.0, 0.0, 1.0]), |(v, _)| {
            (pose[*v as usize].position, pose[*v as usize].normal)
        });
    let mut rgb = vec![0u8; SIDE * PANELS * SIDE * 3];
    for view in 0..PANELS {
        // (view direction, centre, half width, near plane in front of the centre)
        let (dir, centre, reach, near) = if view < 3 {
            let a = view as f32 * std::f32::consts::TAU / 3.0;
            // Slightly upward, from under the chin.
            let d = [-a.cos(), 0.35, -a.sin()];
            (scale(d, 1.0 / length(d)), centre, reach, f32::NEG_INFINITY)
        } else {
            // Into the surface along the worst vertex's normal, cut 1 cm in front of it.
            let mut d = scale(worst_normal, -1.0);
            if length(cross(d, [0.0, 1.0, 0.0])) < 0.2 {
                d = [d[0] + 0.5, d[1], d[2]];
            }
            (scale(d, 1.0 / length(d)), worst, 0.01, -0.01)
        };
        let right = {
            let r = cross(dir, [0.0, 1.0, 0.0]);
            scale(r, 1.0 / length(r))
        };
        let up = cross(right, dir);
        let project = |p: V3| {
            let q = sub(p, centre);
            let px = (dot(q, right) / reach * 0.5 + 0.5) * SIDE as f32;
            let py = (0.5 - dot(q, up) / reach * 0.5) * SIDE as f32;
            [px, py, dot(q, dir)]
        };
        let mut depth = vec![f32::INFINITY; SIDE * SIDE];
        let mut colour = vec![[24u8, 24, 28]; SIDE * SIDE];
        for (n, t) in indices.as_chunks::<3>().0.iter().enumerate() {
            let p = t.map(|i| pose[i as usize].position);
            let normal = cross(sub(p[1], p[0]), sub(p[2], p[0]));
            let area = length(normal);
            if area <= 1e-12 {
                continue;
            }
            let lit = 0.35 + 0.65 * (dot(normal, dir) / area).abs();
            let base = if t.iter().all(|i| head.contains(i)) {
                [235.0, 170.0, 130.0]
            } else {
                // Host submeshes in alternating tints (the head mesh apart from the clothes).
                let sub = submesh_starts.iter().filter(|s| **s <= n * 3).count();
                [
                    [120.0, 140.0, 175.0],
                    [110.0, 170.0, 120.0],
                    [170.0, 130.0, 180.0],
                ][sub % 3]
            };
            let c = base.map(|b: f32| (b * lit).min(255.0) as u8);
            let s = p.map(project);
            let lo_x = s
                .iter()
                .map(|q| q[0])
                .fold(f32::INFINITY, f32::min)
                .max(0.0) as usize;
            let hi_x = (s
                .iter()
                .map(|q| q[0])
                .fold(f32::NEG_INFINITY, f32::max)
                .ceil() as usize)
                .min(SIDE - 1);
            let lo_y = s
                .iter()
                .map(|q| q[1])
                .fold(f32::INFINITY, f32::min)
                .max(0.0) as usize;
            let hi_y = (s
                .iter()
                .map(|q| q[1])
                .fold(f32::NEG_INFINITY, f32::max)
                .ceil() as usize)
                .min(SIDE - 1);
            let edge = |a: [f32; 3], b: [f32; 3], x: f32, y: f32| {
                (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0])
            };
            let whole = edge(s[0], s[1], s[2][0], s[2][1]);
            if whole.abs() < 1e-9 || lo_x > hi_x || lo_y > hi_y {
                continue;
            }
            for y in lo_y..=hi_y {
                for x in lo_x..=hi_x {
                    let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                    let w = [
                        edge(s[1], s[2], fx, fy) / whole,
                        edge(s[2], s[0], fx, fy) / whole,
                        edge(s[0], s[1], fx, fy) / whole,
                    ];
                    if w.iter().any(|k| *k < 0.0) {
                        continue;
                    }
                    let z = w[0] * s[0][2] + w[1] * s[1][2] + w[2] * s[2][2];
                    let at = y * SIDE + x;
                    if z >= near && z < depth[at] {
                        depth[at] = z;
                        colour[at] = c;
                    }
                }
            }
        }
        for (v, gap) in rim {
            let q = project(pose[*v as usize].position);
            let (cx, cy) = (q[0] as i64, q[1] as i64);
            if cx < 0 || cy < 0 || cx >= SIDE as i64 || cy >= SIDE as i64 {
                continue;
            }
            // Only dots the surface does not cover (a hair of slack for the rim's own triangles).
            if q[2] > depth[cy as usize * SIDE + cx as usize] + reach * 0.01 {
                continue;
            }
            let c = if *gap < 0.0005 {
                [40, 220, 60]
            } else if *gap < 0.001 {
                [240, 220, 40]
            } else {
                [255, 40, 40]
            };
            for dy in -2i64..=2 {
                for dx in -2i64..=2 {
                    let (x, y) = (cx + dx, cy + dy);
                    if x >= 0 && y >= 0 && x < SIDE as i64 && y < SIDE as i64 {
                        colour[y as usize * SIDE + x as usize] = c;
                    }
                }
            }
        }
        for y in 0..SIDE {
            for x in 0..SIDE {
                let o = (y * SIDE * PANELS + view * SIDE + x) * 3;
                rgb[o..o + 3].copy_from_slice(&colour[y * SIDE + x]);
            }
        }
    }
    // The panels side by side: SIDE * PANELS wide, SIDE high.
    let file = std::fs::File::create(path).expect("create the picture");
    let mut enc = png::Encoder::new(
        std::io::BufWriter::new(file),
        (SIDE * PANELS) as u32,
        SIDE as u32,
    );
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .and_then(|mut w| w.write_image_data(&rgb))
        .expect("write the picture");
}

/// The head is built against the HD host (`models_hd`, 1312 triangles for the bald hero): the
/// game refuses it on the shipped `.msb` (328), so the hero loads with HD models on.
#[test]
fn the_neck_rim_stays_on_the_host_through_a_talk_cycle() {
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
    let asset = read_glb(&bytes).expect("the head asset reads");
    let input = Arc::new(head_input(asset));
    sf_render::face_head::set_provider(move |stem: &str| {
        stem.eq_ignore_ascii_case(HOST).then(|| input.clone())
    });

    // The creation screen's head index picks the head mesh: take the first look that has the host.
    let model = (1..=32u16)
        .find_map(|head| {
            let look = HeroLook {
                head,
                female: false,
            };
            let recipe = art.dress(&hero(), look)?;
            let model = FigureModel::load(&art, &recipe).ok()?;
            model.name.contains(HOST).then_some(model)
        })
        .unwrap_or_else(|| panic!("no hero look (heads 1..=32) uses {HOST}"));
    let head = model
        .face_head()
        .unwrap_or_else(|| panic!("no face head on the model '{}'", model.name));
    let head_range = head.first_vertex..head.first_vertex + head.vertex_count;
    let indices = &model.mesh.indices;

    // The rim: head border vertices (edges used by one head triangle) on the host at rest.
    let weights: Vec<f32> = Vec::new();
    let rest = model.pose_face_variant(None, 0.0, 0.0, &weights);
    let rest_host = with_boxes(visible_host(indices, &rest, head_range.clone()));
    // The head's parts are separate primitives: where two meet (skin and strip, strip and host
    // patch) each has its own copy of the shared vertices. Those copies are welded by bind
    // position first, or every join between parts would count as border.
    let bind = &model.mesh.vertices;
    let mut first_at: HashMap<[i64; 3], u32> = HashMap::new();
    let weld: HashMap<u32, u32> = head_range
        .clone()
        .map(|v| {
            let key = bind[v as usize]
                .position
                .map(|c| (f64::from(c) / WELD_M).round() as i64);
            (v, *first_at.entry(key).or_insert(v))
        })
        .collect();
    let mut edges: HashMap<(u32, u32), u32> = HashMap::new();
    for t in indices.as_chunks::<3>().0 {
        if !t.iter().all(|i| head_range.contains(i)) {
            continue;
        }
        let t = t.map(|i| weld[&i]);
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            if a == b {
                continue;
            }
            *edges.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    let mut border: Vec<u32> = edges
        .iter()
        .filter(|(_, &n)| n == 1)
        .flat_map(|(&(a, b), _)| [a, b])
        .collect();
    border.sort_unstable();
    border.dedup();
    // The openings' feature vertices (eyes, teeth, mouth inside): border vertices
    // next to them are lid/lip rims, not the seam (see the file doc).
    let opening_feats: Vec<V3> = model
        .mesh
        .submeshes
        .iter()
        .filter(|s| {
            head.part_materials.iter().any(|(m, k)| {
                *m == s.material
                    && matches!(
                        k,
                        HeadPartKind::Eye | HeadPartKind::Teeth | HeadPartKind::Mouth
                    )
            })
        })
        .flat_map(|s| {
            model.mesh.indices[s.first_index..s.first_index + s.index_count]
                .iter()
                .map(|i| rest[*i as usize].position)
        })
        .collect();
    let rim: Vec<u32> = border
        .into_iter()
        .filter(|&v| nearest(rest[v as usize].position, &rest_host) <= SEAM_REST_M)
        .filter(|&v| {
            opening_feats
                .iter()
                .all(|f| length(sub(*f, rest[v as usize].position)) > OPENING_REACH_M)
        })
        .collect();
    assert!(!rim.is_empty(), "no rim vertex lies on the host at rest");
    let clip = model
        .clip_variant(ClipKind::Talk, 0)
        .expect("the hero has a talk movie")
        .1;
    let (lo, hi) = rest
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |a, v| {
            (a.0.min(v.position[1]), a.1.max(v.position[1]))
        });
    eprintln!(
        "{}: head {} vertices, {} hidden triangles, rim {} vertices, body height {:.3} (model units), talk {:.2} s",
        model.name,
        head.vertex_count,
        head.hidden_triangles,
        rim.len(),
        hi - lo,
        clip.duration
    );

    let mut worst = (0.0f32, 0usize, 0u32);
    for k in 0..FRAMES {
        let t = clip.duration * k as f32 / FRAMES as f32;
        let pose = model.pose_face_variant(Some((ClipKind::Talk, 0)), t, 0.0, &weights);
        let host = with_boxes(visible_host(indices, &pose, head_range.clone()));
        let (mut sum, mut max, mut at) = (0.0f32, 0.0f32, 0u32);
        for &v in &rim {
            let d = nearest(pose[v as usize].position, &host);
            sum += d;
            if d > max {
                max = d;
                at = v;
            }
        }
        let mean = sum / rim.len() as f32;
        eprintln!(
            "frame {k:2} (t {t:.3} s): rim gap mean {:.3} mm, max {:.3} mm (vertex {at})",
            mean * 1000.0,
            max * 1000.0
        );
        if max > worst.0 {
            worst = (max, k, at);
        }
    }
    eprintln!(
        "worst: {:.3} mm at frame {} vertex {}",
        worst.0 * 1000.0,
        worst.1,
        worst.2
    );
    {
        // The welded copies must stay together through the movie too (a crack between parts).
        let mut drift = (0.0f32, 0u32, 0.0f32);
        for k in 0..FRAMES {
            let t = clip.duration * k as f32 / FRAMES as f32;
            let pose = model.pose_face_variant(Some((ClipKind::Talk, 0)), t, 0.0, &weights);
            for (v, w) in &weld {
                if v != w {
                    let d = length(sub(pose[*v as usize].position, pose[*w as usize].position));
                    if d > drift.0 {
                        drift = (d, *v, t);
                    }
                }
            }
        }
        eprintln!(
            "part joins: {} welded copies, widest {:.4} mm (vertex {} at t {:.3})",
            weld.iter().filter(|(v, w)| v != w).count(),
            drift.0 * 1000.0,
            drift.1,
            drift.2
        );
        assert!(
            drift.0 <= BOUND_M,
            "two head parts come apart: {:.3} mm at vertex {} (bound {:.1} mm)",
            drift.0 * 1000.0,
            drift.1,
            BOUND_M * 1000.0
        );
    }
    if let Some(dir) = std::env::var_os("FACE_SEAM_PICTURES").map(PathBuf::from) {
        std::fs::create_dir_all(&dir).expect("the picture folder");
        let worst_t = clip.duration * worst.1 as f32 / FRAMES as f32;
        for (label, movie, t) in [
            ("rest", None, 0.0),
            ("worst", Some((ClipKind::Talk, 0)), worst_t),
        ] {
            let pose = model.pose_face_variant(movie, t, 0.0, &weights);
            let host = with_boxes(visible_host(indices, &pose, head_range.clone()));
            let gaps: Vec<(u32, f32)> = rim
                .iter()
                .map(|&v| (v, nearest(pose[v as usize].position, &host)))
                .collect();
            let path = dir.join(format!("seam_{label}.png"));
            let starts: Vec<usize> = model.mesh.submeshes.iter().map(|s| s.first_index).collect();
            seam_picture(&path, &pose, indices, head_range.clone(), &gaps, &starts);
            eprintln!("picture {} (t {t:.3} s)", path.display());
        }
    }
    assert!(
        worst.0 <= BOUND_M,
        "the neck rim leaves the host: {:.3} mm at frame {} vertex {} (bound {:.1} mm)",
        worst.0 * 1000.0,
        worst.1,
        worst.2,
        BOUND_M * 1000.0
    );
}

#[test]
fn the_closest_point_on_a_triangle_matches_the_analytic_cases() {
    // No corpus needed: the distance the measurement above takes is this projection.
    let a = [0.0, 0.0, 0.0];
    let b = [1.0, 0.0, 0.0];
    let c = [0.0, 1.0, 0.0];
    let near = |p: V3, q: V3| (0..3).all(|k| (p[k] - q[k]).abs() < 1e-6);
    assert!(near(
        closest_on_triangle([0.2, 0.2, 0.5], a, b, c),
        [0.2, 0.2, 0.0]
    ));
    assert!(near(closest_on_triangle([-1.0, -1.0, 0.0], a, b, c), a));
    assert!(near(closest_on_triangle([2.0, 0.0, 0.0], a, b, c), b));
    assert!(near(
        closest_on_triangle([0.5, 0.5, 1.0], a, b, c),
        [0.5, 0.5, 0.0]
    ));
}

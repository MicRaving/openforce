// SPDX-License-Identifier: GPL-3.0-or-later
//! The front view of a hero's face with its modelled head at rest and without it (heroface81): a
//! small CPU rasteriser over the posed figure, textured and lit by one fixed light, plus a part
//! map (which head part or shipped triangle each pixel shows). A tool, not a gate:
//! `face_look <out_dir> [male|female] [head]` with `SPELLFORCE_INSTALL` and `OPENFORCE_GAMEDATA`.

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
use sf_render::scene::Vertex;
use sf_render::{Art, FigureModel, HeroLook};
use std::path::PathBuf;
use std::sync::Arc;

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

/// Morph targets as entries per vertex (`n` of them).
fn morph_entries(targets: &[sf_face::head_asset::HeadTarget], n: usize) -> Vec<Vec<MorphEntry>> {
    let mut out: Vec<Vec<MorphEntry>> = vec![Vec::new(); n];
    for t in targets {
        for d in &t.deltas {
            if let Some(list) = out.get_mut(d.vertex as usize) {
                list.push(MorphEntry {
                    shape: t.shape as u32,
                    position: d.position,
                    normal: d.normal,
                });
            }
        }
    }
    out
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
            let morph = morph_entries(&p.targets, p.positions.len());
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
        cut: asset.cut.map(|c| sf_render::face_head::cut::HeadCut {
            host_hash: c.host_hash,
            jaw: sf_face::synth::shape_index("jawOpen").unwrap_or(0) as u32,
            skins: c
                .skins
                .into_iter()
                .map(|s| sf_render::face_head::cut::CutSkin {
                    submesh: s.submesh,
                    corners: s
                        .corners
                        .iter()
                        .map(|c| (c.triangle, c.weights()))
                        .collect(),
                    morph: morph_entries(&s.targets, s.corners.len()),
                    indices: s.indices,
                })
                .collect(),
        }),
        textures: asset
            .textures
            .into_iter()
            .map(|t| (t.width, t.height, t.rgba))
            .collect(),
        targets: sf_face::synth::N_SHAPES as u32,
    }
}

const SIZE: usize = 640;

fn main() {
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().expect("face_look <out> [male|female] [head]"));
    let female = args.next().is_some_and(|s| s == "female");
    let head_no: u16 = args.next().and_then(|s| s.parse().ok()).unwrap_or(1);
    std::fs::create_dir_all(&out).unwrap();
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").expect("install"));
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    sf_render::hd_models::set_hd_models(true);
    let gamedata = sf_assets::GamedataDir::resolve_shard().expect("game folder");
    art.set_curated_textures(Some(gamedata.clone()));
    sf_render::hd_models::set_gamedata_dir(gamedata.clone());
    let sources = gamedata.sources();
    let recipe = art
        .dress(
            &hero(),
            HeroLook {
                head: head_no,
                female,
            },
        )
        .unwrap();
    let host = recipe
        .meshes
        .iter()
        .find(|m| m.contains("_head_"))
        .unwrap()
        .to_ascii_lowercase();
    let asset = if let Some(dir) = std::env::var_os("FACE_LOOK_HEAD_DIR") {
        std::fs::read(PathBuf::from(dir).join(format!("{host}.glb"))).ok()
    } else {
        sources.read(&format!("faces/heads/{host}.glb"))
    }
    .expect("head asset");
    let input = Arc::new(head_input(read_glb(&asset).unwrap()));
    let stem = host.clone();
    sf_render::face_head::set_provider(move |s: &str| {
        s.eq_ignore_ascii_case(&stem).then(|| input.clone())
    });
    sf_render::face_head::set_loading(sf_render::face_head::HeadLoading::OnRequest);
    let model = sf_render::face_head::with_heads(|| FigureModel::load(&art, &recipe)).unwrap();
    let head = model.face_head().unwrap().clone();
    let zeros = vec![0.0f32; sf_face::synth::N_SHAPES];
    let plain = model.pose(None, 0.0, 0.0);
    let rest = model.pose_face(None, 0.0, 0.0, &zeros);
    let range = head.first_vertex as usize..(head.first_vertex + head.vertex_count) as usize;
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    for v in &rest[range.clone()] {
        for k in 0..3 {
            lo[k] = lo[k].min(v.position[k]);
            hi[k] = hi[k].max(v.position[k]);
        }
    }
    eprintln!("{host}: head box {lo:?}..{hi:?}");
    let cx = (lo[2] + hi[2]) / 2.0;
    let cz = (lo[1] + hi[1]) / 2.0 + 0.01;
    let half = ((hi[2] - lo[2]).max(hi[1] - lo[1])) / 2.0 * 1.05;
    for (name, verts) in [("plain", &plain), ("rest", &rest)] {
        let (rgb, ids) = draw(&model, &head, verts, cx, cz, half);
        save(&out.join(format!("{host}_{name}.png")), &rgb);
        save(&out.join(format!("{host}_{name}_parts.png")), &ids);
    }
}

fn save(path: &std::path::Path, rgb: &[u8]) {
    let f = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), SIZE as u32, SIZE as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(rgb).unwrap();
}

/// The colour of a head part kind in the part map.
fn kind_colour(k: Option<HeadPartKind>) -> [u8; 3] {
    match k {
        None => [128, 128, 128],
        Some(HeadPartKind::Skin) => [230, 180, 140],
        Some(HeadPartKind::Eye) => [0, 200, 0],
        Some(HeadPartKind::Mouth) => [200, 0, 0],
        Some(HeadPartKind::Teeth) => [255, 255, 255],
        Some(HeadPartKind::Hair) => [120, 60, 0],
        Some(HeadPartKind::Cornea) => [0, 0, 255],
        Some(HeadPartKind::Lashes) => [255, 0, 255],
        Some(HeadPartKind::Brows) => [0, 255, 255],
        Some(HeadPartKind::Lid) => [255, 160, 0],
    }
}

fn draw(
    model: &FigureModel,
    head: &sf_render::face_head::FaceHead,
    verts: &[Vertex],
    cx: f32,
    cz: f32,
    half: f32,
) -> (Vec<u8>, Vec<u8>) {
    let mut depth = vec![f32::MAX; SIZE * SIZE];
    let mut rgb = vec![40u8; SIZE * SIZE * 3];
    let mut ids = vec![0u8; SIZE * SIZE * 3];
    let light = {
        let l = [1.0f32, 0.6, 0.3];
        let n = (l[0] * l[0] + l[1] * l[1] + l[2] * l[2]).sqrt();
        [l[0] / n, l[1] / n, l[2] / n]
    };
    // Skin-part materials get a distinct shade per part (index among the head's skin parts).
    let mut skin_rank: std::collections::HashMap<usize, usize> = Default::default();
    for (m, k) in &head.part_materials {
        if *k == HeadPartKind::Skin {
            let n = skin_rank.len();
            skin_rank.insert(*m, n);
        }
    }
    let textures: Vec<Option<(u32, u32, Vec<u8>)>> = model
        .textures
        .iter()
        .map(|t| t.texels().ok().map(|x| (t.width, t.height, x.into_owned())))
        .collect();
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
        let tex = mat
            .texture
            .and_then(|t| textures.get(t))
            .and_then(|t| t.as_ref());
        let mut idc = kind_colour(kind);
        if let Some(r) = skin_rank.get(&s.material) {
            idc = [idc[0], idc[1].saturating_sub(40 * *r as u8), idc[2]];
        }
        let idx = &model.mesh.indices[s.first_index..s.first_index + s.index_count];
        for t in idx.as_chunks::<3>().0 {
            let v = t.map(|i| verts[i as usize]);
            let p = v.map(|v| {
                (
                    ((v.position[2] - cx) / half * 0.5 + 0.5) * SIZE as f32,
                    ((cz - v.position[1]) / half * 0.5 + 0.5) * SIZE as f32,
                    -v.position[0],
                )
            });
            let area =
                (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[2].0 - p[0].0) * (p[1].1 - p[0].1);
            if area.abs() < 1e-9 {
                continue;
            }
            let x0 = p
                .iter()
                .map(|q| q.0)
                .fold(f32::MAX, f32::min)
                .floor()
                .max(0.0) as i32;
            let x1 = p
                .iter()
                .map(|q| q.0)
                .fold(f32::MIN, f32::max)
                .ceil()
                .min(SIZE as f32 - 1.0) as i32;
            let y0 = p
                .iter()
                .map(|q| q.1)
                .fold(f32::MAX, f32::min)
                .floor()
                .max(0.0) as i32;
            let y1 = p
                .iter()
                .map(|q| q.1)
                .fold(f32::MIN, f32::max)
                .ceil()
                .min(SIZE as f32 - 1.0) as i32;
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let w0 = ((p[1].0 - px) * (p[2].1 - py) - (p[2].0 - px) * (p[1].1 - py)) / area;
                    let w1 = ((p[2].0 - px) * (p[0].1 - py) - (p[0].0 - px) * (p[2].1 - py)) / area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                        continue;
                    }
                    let z = w0 * p[0].2 + w1 * p[1].2 + w2 * p[2].2;
                    let o = y as usize * SIZE + x as usize;
                    if z >= depth[o] {
                        continue;
                    }
                    let uv = [0, 1].map(|k| w0 * v[0].uv[k] + w1 * v[1].uv[k] + w2 * v[2].uv[k]);
                    let mut c = [
                        mat.base_color[0],
                        mat.base_color[1],
                        mat.base_color[2],
                        mat.base_color[3],
                    ];
                    if let Some((tw, th, px)) = tex {
                        let u = ((uv[0].rem_euclid(1.0) * *tw as f32) as u32).min(tw - 1);
                        let vv = ((uv[1].rem_euclid(1.0) * *th as f32) as u32).min(th - 1);
                        let i = ((vv * tw + u) * 4) as usize;
                        if let Some(tx) = px.get(i..i + 4) {
                            for k in 0..4 {
                                c[k] *= f32::from(tx[k]) / 255.0;
                            }
                        }
                    }
                    if mat.blend.alpha_tested() && c[3] < 0.5 {
                        continue;
                    }
                    depth[o] = z;
                    let n = [0, 1, 2]
                        .map(|k| w0 * v[0].normal[k] + w1 * v[1].normal[k] + w2 * v[2].normal[k]);
                    let nl = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-6);
                    let lambert =
                        ((n[0] * light[0] + n[1] * light[1] + n[2] * light[2]) / nl).max(0.0);
                    let shade = 0.45 + 0.75 * lambert;
                    for k in 0..3 {
                        rgb[o * 3 + k] = (c[k] * shade * 255.0).clamp(0.0, 255.0) as u8;
                        ids[o * 3 + k] = idc[k];
                    }
                }
            }
        }
    }
    (rgb, ids)
}

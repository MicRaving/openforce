// SPDX-License-Identifier: GPL-3.0-or-later
//! The painted and the modelled eyes of head assets in one window (lane elfeyes183, ours):
//! `eyeshape <heads_dir> <out_dir> <stem>...` with `SPELLFORCE_CORPUS` and `OPENFORCE_GAMEDATA`
//! set. For each eye of `<heads_dir>/<stem>.glb`, seen from in front with the eyeball's middle in
//! the middle of the picture and the nose on the left: `<stem>_<k>_paint.png` the shipped
//! face's paint, `<stem>_<k>_model.png` the modelled eye, `<stem>_<k>_mask.png` white where the
//! eyeball shows. One pixel is [`STEP`] head widths. Game-derived pictures: under `target\` only.

#![allow(
    clippy::needless_range_loop,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_face::head_asset::{encode_png, read_glb, HeadTexture, PartKind};
use sf_face::v3::{self, V3};
use sf_facefit::host;
use sf_facefit::pipeline;
use sf_facefit::surface::TriGrid;

/// Head widths a pixel, and the window's half size in pixels.
const STEP: f32 = 0.002;
const HALF: (i32, i32) = (110, 70);

fn main() {
    let corpus = host::corpus_dir().expect("SPELLFORCE_CORPUS");
    let mut args = std::env::args().skip(1);
    let heads = PathBuf::from(args.next().expect("heads dir"));
    let out = PathBuf::from(args.next().expect("out dir"));
    std::fs::create_dir_all(&out).unwrap();
    let gamedata = sf_assets::GamedataDir::resolve().expect("OPENFORCE_GAMEDATA");
    for stem in args {
        let asset = read_glb(&std::fs::read(heads.join(format!("{stem}.glb"))).unwrap()).unwrap();
        let mut src = pipeline::gather_from_corpus(&corpus, &stem, None).expect("sources");
        src.hd = gamedata
            .sources()
            .read(&format!("models_hd/{}.glb", stem.to_ascii_lowercase()));
        let host = pipeline::host_of(&src, &mut String::new()).expect("host");
        let f = &host.rig.frame;
        let hw = host.rig.head_width;
        let forward = v3::normalize(f.forward);
        let up = v3::normalize(v3::sub(f.up, v3::scale(forward, v3::dot(f.up, forward))));
        let side = v3::cross(up, forward);
        let nose = host.rig.landmarks.nose_tip.pos;
        let texture = host.texture.as_ref().expect("texture");
        let face = TriGrid::new(&host.fit.positions, &host.fit.triangles);
        // The head's opaque parts in one mesh, each triangle with its part and corners.
        let mut positions: Vec<V3> = Vec::new();
        let mut triangles: Vec<[u32; 3]> = Vec::new();
        let mut of: Vec<(usize, [u32; 3])> = Vec::new();
        let mut balls: Vec<V3> = Vec::new();
        for (p, prim) in asset.primitives.iter().enumerate() {
            if prim.part == PartKind::Eye {
                let n = prim.positions.len().max(1) as f32;
                let sum = prim.positions.iter().fold([0.0; 3], |a, q| v3::add(a, *q));
                balls.push(v3::scale(sum, 1.0 / n));
            }
            if prim.part.uses_alpha() {
                continue;
            }
            let base = positions.len() as u32;
            positions.extend(&prim.positions);
            for t in prim.indices.as_chunks::<3>().0 {
                triangles.push(t.map(|v| v + base));
                of.push((p, *t));
            }
        }
        let model = TriGrid::new(&positions, &triangles);
        for (k, ball) in balls.iter().enumerate() {
            let outward = v3::dot(v3::sub(*ball, nose), side).signum();
            let (w, h) = (2 * HALF.0 + 1, 2 * HALF.1 + 1);
            let mut pictures = [0usize; 3].map(|_| vec![0u8; (w * h * 4) as usize]);
            for j in 0..h {
                for i in 0..w {
                    let at = v3::add(
                        v3::add(*ball, v3::scale(forward, 0.5 * hw)),
                        v3::add(
                            v3::scale(side, outward * (i - HALF.0) as f32 * STEP * hw),
                            v3::scale(up, (HALF.1 - j) as f32 * STEP * hw),
                        ),
                    );
                    let ahead = v3::scale(forward, -1.0);
                    let mut put = |n: usize, c: [f32; 3]| {
                        let o = ((j * w + i) * 4) as usize;
                        for a in 0..3 {
                            pictures[n][o + a] = (c[a] * 255.0).clamp(0.0, 255.0) as u8;
                        }
                        pictures[n][o + 3] = 255;
                    };
                    put(2, [0.0; 3]);
                    if let Some(hit) = face.ray_ahead_exact(at, ahead, hw) {
                        let uv = host.fit.uv_at(hit.triangle, hit.bary);
                        put(0, texture.sample_bilinear(uv[0], uv[1]));
                    }
                    if let Some(hit) = model.ray_ahead_exact(at, ahead, hw) {
                        let (p, t) = of[hit.triangle];
                        let prim = &asset.primitives[p];
                        let mut uv = [0.0f32; 2];
                        for (c, v) in t.iter().enumerate() {
                            for a in 0..2 {
                                uv[a] += prim.uvs[*v as usize][a] * hit.bary[c];
                            }
                        }
                        let colour = prim.base_colour.map_or([0.5; 3], |t| {
                            let t = &asset.textures[t];
                            let at = |v: f32, n: u32| {
                                ((v.rem_euclid(1.0) * n as f32) as u32).min(n - 1) as usize
                            };
                            let o =
                                (at(uv[1], t.height) * t.width as usize + at(uv[0], t.width)) * 4;
                            [0, 1, 2].map(|a| f32::from(t.rgba[o + a]) / 255.0)
                        });
                        put(1, colour);
                        if prim.part == PartKind::Eye {
                            put(2, [1.0; 3]);
                        }
                    }
                }
            }
            for (name, rgba) in ["paint", "model", "mask"].iter().zip(pictures) {
                let png = encode_png(&HeadTexture {
                    width: w as u32,
                    height: h as u32,
                    rgba,
                })
                .unwrap();
                std::fs::write(out.join(format!("{stem}_{k}_{name}.png")), png).unwrap();
            }
        }
        println!("{stem}: head width {:.1} mm", hw * 1000.0);
    }
}

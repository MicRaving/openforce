// SPDX-License-Identifier: GPL-3.0-or-later
//! One triage sheet per head asset (lane facefit69, ours): `head_triage <gamedata> <out_dir>
//! [stem...]` with `SPELLFORCE_CORPUS` set. Three pictures of the same head at the same view:
//!
//! 1. the shipped face with its paint;
//! 2. the modelled head at rest over the shipped face with its paint: doubled eyes or lips and
//!    floating or sunken parts show here;
//! 3. the shipped paint with the census's marks: green cross = the painted eye the census took,
//!    red ring = the modelled eye opening, cyan cross = the painted lip line, blue ring = the
//!    modelled lip line.
//!
//! A head's flag is real when the green/cyan mark sits on the painted feature and the modelled
//! feature is away from it (or doubled); it is a census misread when the mark is not on the
//! feature at all. Game-derived: point `out_dir` under `target\`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::path::PathBuf;

use sf_face::head_asset::{read_glb, HeadAsset, PartKind};
use sf_face::library::{face_sources, read_face_file};
use sf_face::plot::{Canvas, Rgba};
use sf_face::preview::View;
use sf_face::v3::{self, V3};
use sf_facefit::census::{self, HeadMeasure};
use sf_facefit::host::{self, Host};
use sf_facefit::render::{blit, face_view, render_parts, ImageRef, Paint, Part};

const CELL: u32 = 560;
const BACKGROUND: Rgba = [24, 26, 30, 255];

fn main() {
    let corpus = host::corpus_dir().expect("SPELLFORCE_CORPUS");
    let mut args = std::env::args().skip(1);
    let gamedata = PathBuf::from(
        args.next()
            .expect("head_triage <gamedata> <out_dir> [stem...]"),
    );
    let out = PathBuf::from(
        args.next()
            .expect("head_triage <gamedata> <out_dir> [stem...]"),
    );
    let only: Vec<String> = args.collect();
    let sources = face_sources(&gamedata);
    let mut stems: Vec<String> = sources
        .names_under("faces/heads/")
        .into_iter()
        .filter_map(|n| {
            n.strip_prefix("faces/heads/")
                .and_then(|n| n.strip_suffix(".glb"))
                .map(str::to_string)
        })
        .collect();
    stems.sort();
    if !only.is_empty() {
        stems.retain(|s| only.iter().any(|o| o.eq_ignore_ascii_case(s)));
    }
    std::fs::create_dir_all(&out).unwrap();
    for stem in &stems {
        let Some(bytes) = read_face_file(&sources, &format!("heads/{stem}.glb")) else {
            println!("{stem}: no head asset");
            continue;
        };
        let asset = match read_glb(&bytes) {
            Ok(a) => a,
            Err(e) => {
                println!("{stem}: head asset refused: {e}");
                continue;
            }
        };
        let host = match Host::load(&corpus, stem) {
            Ok(h) => h,
            Err(e) => {
                println!("{stem}: no host: {e}");
                continue;
            }
        };
        let m = census::measure(&host, &asset);
        let path = out.join(format!("{stem}.png"));
        std::fs::write(&path, sheet(&host, &asset, &m).to_png().unwrap()).unwrap();
        println!(
            "{stem}: eyes {:?}/{:?} mouth {:?} -> {}",
            m.eye[0].map(|d| d * 1000.0),
            m.eye[1].map(|d| d * 1000.0),
            m.mouth.map(|d| d * 1000.0),
            path.display()
        );
    }
}

/// The view the sheets use: between the eyes and the mouth, from the front.
fn view_of(host: &Host) -> View {
    let l = &host.rig.landmarks;
    let eyes = v3::scale(v3::add(l.eye_left.pos, l.eye_right.pos), 0.5);
    let centre = v3::lerp(l.mouth_centre.pos, eyes, 0.45);
    let f = host.rig.frame.forward;
    let azimuth = (-f[0]).atan2(-f[1]).to_degrees();
    face_view(centre, 0.62 * host.rig.head_width, azimuth)
}

/// The shipped face as a textured part.
fn shipped(host: &Host) -> Part<'_> {
    let s = &host.smooth;
    let mut uvs = vec![[0.0f32; 2]; s.positions.len()];
    for (t, tri) in s.triangles.iter().enumerate() {
        for k in 0..3 {
            if let (Some(v), Some(uv)) = (tri.get(k), s.corner_uv.get(t * 3 + k)) {
                if let Some(slot) = uvs.get_mut(*v as usize) {
                    *slot = *uv;
                }
            }
        }
    }
    let paint = match &host.texture {
        Some(t) => Paint::Texture(ImageRef {
            width: t.width,
            height: t.height,
            rgba: &t.rgba,
        }),
        None => Paint::Flat([0.7, 0.6, 0.55]),
    };
    Part {
        name: "shipped".into(),
        positions: s.positions.clone(),
        uvs,
        triangles: s.triangles.clone(),
        paint,
        gloss: 0.0,
        normals: None,
    }
}

/// The modelled head's parts with their baked textures over the shipped face with its paint
/// (what the game draws at rest): a doubled eye or lip line shows as paint beside the modelled
/// feature.
fn modelled<'a>(host: &'a Host, asset: &'a HeadAsset) -> Vec<Part<'a>> {
    let mut parts: Vec<Part<'a>> = vec![shipped(host)];
    for p in asset
        .primitives
        .iter()
        .filter(|p| p.part != PartKind::Cornea)
    {
        let paint = match p.base_colour.and_then(|i| asset.textures.get(i)) {
            Some(t) => Paint::Texture(ImageRef {
                width: t.width,
                height: t.height,
                rgba: &t.rgba,
            }),
            None => Paint::Flat([0.6, 0.45, 0.36]),
        };
        parts.push(Part {
            name: p.part.label().into(),
            positions: p.positions.clone(),
            uvs: p.uvs.clone(),
            triangles: p.indices.as_chunks::<3>().0.to_vec(),
            paint,
            gloss: if matches!(p.part, PartKind::Eye | PartKind::Mouth) {
                1.0
            } else {
                0.0
            },
            normals: None,
        });
    }
    parts
}

fn cross(c: &mut Canvas, p: V3, view: &View, colour: Rgba, arm: i32) {
    let q = view.project(p, CELL);
    let (x, y) = (q[0] as i32, q[1] as i32);
    for d in -arm..=arm {
        c.put(x + d, y, colour);
        c.put(x, y + d, colour);
    }
}

fn ring(c: &mut Canvas, p: V3, view: &View, colour: Rgba, radius: i32) {
    let q = view.project(p, CELL);
    let (x, y) = (q[0] as i32, q[1] as i32);
    let mut a = 0.0f32;
    while a < 360.0 {
        let (s, co) = a.to_radians().sin_cos();
        c.put(
            x + (co * radius as f32) as i32,
            y + (s * radius as f32) as i32,
            colour,
        );
        a += 4.0;
    }
}

fn sheet(host: &Host, asset: &HeadAsset, m: &HeadMeasure) -> Canvas {
    let view = view_of(host);
    let mut canvas = Canvas::new(CELL * 3, CELL + 24, BACKGROUND);
    let labels = [
        "shipped paint",
        "modelled head",
        "marks: paint / eye / mouth",
    ];
    for (k, label) in labels.iter().enumerate() {
        canvas.text(
            k as i32 * CELL as i32 + 8,
            6,
            2,
            label,
            [230, 230, 230, 255],
        );
    }
    // 1. The shipped paint.
    let paint = render_parts(&[shipped(host)], view, CELL, 2, BACKGROUND);
    blit(&mut canvas, &paint, 0, 24);
    // 2. The modelled head at rest over the shipped face.
    let head = render_parts(&modelled(host, asset), view, CELL, 2, BACKGROUND);
    blit(&mut canvas, &head, CELL as i32, 24);
    // 3. The shipped paint with the census's marks.
    let mut marks = paint;
    // Rings first, crosses over them: a reference within a ring's radius must stay visible.
    for k in 0..2 {
        if let Some(p) = m.modelled_eye[k] {
            ring(&mut marks, p, &view, [240, 60, 60, 255], 11);
        }
    }
    if let Some(p) = m.modelled_mouth {
        ring(&mut marks, p, &view, [80, 120, 240, 255], 11);
    }
    for k in 0..2 {
        if let Some(p) = m.painted_eye[k] {
            cross(&mut marks, p, &view, [60, 220, 90, 255], 12);
        }
    }
    if let Some(p) = m.painted_mouth {
        cross(&mut marks, p, &view, [80, 220, 230, 255], 12);
    }
    blit(&mut canvas, &marks, (CELL * 2) as i32, 24);
    canvas
}

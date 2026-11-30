// SPDX-License-Identifier: GPL-3.0-or-later
//! Run the landmark finder over every figure mesh of the corpus: counts per outcome, and contact
//! sheets (neutral with landmarks | jaw open, 4 heads per row) for review.
//! `face_census out_dir [filter] [max_sheets]` with `SPELLFORCE_CORPUS` set. A tool, not a gate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_assets::{BorDocument, BsiDocument, MsbDocument};
use sf_face::blend::FacePose;
use sf_face::head::HeadMesh;
use sf_face::landmarks::{find_rig, NoRig};
use sf_face::plot::Canvas;
use sf_face::preview::Texture;
use sf_face::shapes::{BakedShapes, Shape};
use sf_face::sheet::{mark_landmarks, pose_picture, CELL};
use sf_face::track::fnv1a64;
use std::collections::BTreeMap;
use std::path::PathBuf;

const PER_SHEET: usize = 24;

fn main() {
    let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").unwrap());
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().unwrap());
    let filter = args.next().unwrap_or_default();
    let max_sheets: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or(4);
    std::fs::create_dir_all(&out).unwrap();
    let mut stems: Vec<String> = std::fs::read_dir(corpus.join("skinning/b20"))
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|n| n.strip_suffix(".msb").map(str::to_string))
        .filter(|s| s.starts_with("figure_") && s.contains(&filter))
        // `SPEAKERS=1`: only the meshes the coverage rules (WP-F6) say speak.
        .filter(|s| {
            std::env::var_os("SPEAKERS").is_none() || sf_face::coverage::classify(s).is_ok()
        })
        .collect();
    stems.sort();
    let mut outcome: BTreeMap<String, usize> = BTreeMap::new();
    let mut cells: Vec<(String, Canvas, Canvas)> = Vec::new();
    let mut rigs = 0usize;
    for stem in &stems {
        let Ok(msb_bytes) = std::fs::read(corpus.join(format!("skinning/b20/{stem}.msb"))) else {
            continue;
        };
        let (Ok(msb), Ok(bsi), Ok(bor)) = (
            MsbDocument::parse(&msb_bytes),
            BsiDocument::load(&corpus.join(format!("skinning/b20/{stem}.bsi"))),
            BorDocument::load(&corpus.join(format!("animation/{stem}.bor"))),
        ) else {
            *outcome.entry("unreadable".into()).or_default() += 1;
            continue;
        };
        let head = HeadMesh::extract(&msb, &bsi, &bor);
        let tex = head.face_texture.as_ref().and_then(|n| {
            let bytes = std::fs::read(corpus.join(format!("texture/{n}.dds"))).ok()?;
            sf_image::decode_dds(&bytes).ok()
        });
        let t = tex.as_ref().map(|d| Texture {
            width: d.width,
            height: d.height,
            rgba: &d.pixels,
        });
        match find_rig(stem, fnv1a64(&msb_bytes), &head, t.as_ref()) {
            Ok(rig) => {
                rigs += 1;
                let key = if rig.landmarks.mouth_centre.confidence > 0.5
                    && rig.landmarks.eye_left.confidence > 0.5
                {
                    "rig (confident)"
                } else {
                    "rig (low confidence)"
                };
                *outcome.entry(key.into()).or_default() += 1;
                std::fs::write(out.join(format!("{stem}.facerig")), rig.to_json().unwrap())
                    .unwrap();
                if cells.len() < PER_SHEET * max_sheets {
                    let baked = BakedShapes::bake(&rig, &head.positions, Some(&head.head_weight));
                    let mut neutral =
                        pose_picture(&head, &rig, &baked, t.as_ref(), &FacePose::default(), 0.0);
                    mark_landmarks(&mut neutral, &rig, 0, 0);
                    let mut open = FacePose::default();
                    open.shapes[Shape::JawOpen as usize] = 1.0;
                    open.mouth_open = 1.0;
                    let jaw = pose_picture(&head, &rig, &baked, t.as_ref(), &open, 0.0);
                    let l = &rig.landmarks;
                    let verdict = match sf_face::coverage::trust(&rig) {
                        Ok(()) => "ok".to_string(),
                        Err(why) => format!("NO: {why}"),
                    };
                    let label = format!(
                        "{} e{:.1}/{:.1} m{:.1} {verdict}",
                        stem.strip_prefix("figure_").unwrap_or(stem),
                        l.eye_left.confidence,
                        l.eye_right.confidence,
                        l.mouth_centre.confidence
                    );
                    cells.push((label, neutral, jaw));
                }
            }
            Err(NoRig::NoHead) => *outcome.entry("no head bone".into()).or_default() += 1,
            Err(NoRig::TooFewVertices(_)) => {
                *outcome.entry("too few head vertices".into()).or_default() += 1
            }
            Err(NoRig::NoFace) => {
                *outcome.entry("head, no face found".into()).or_default() += 1;
                println!("no face: {stem}");
            }
        }
    }
    println!("{} figure meshes, {rigs} rigs: {outcome:?}", stems.len());
    let half = CELL / 2;
    for (k, chunk) in cells.chunks(PER_SHEET).enumerate() {
        let cols = 4u32;
        let rows = (chunk.len() as u32).div_ceil(cols);
        let mut sheet = Canvas::new(cols * 2 * half, rows * (half + 14), [10, 10, 12, 255]);
        for (i, (stem, a, b)) in chunk.iter().enumerate() {
            let (cx, cy) = (
                (i as u32 % cols) * 2 * half,
                (i as u32 / cols) * (half + 14),
            );
            for (j, pic) in [a, b].iter().enumerate() {
                for y in 0..half {
                    for x in 0..half {
                        let s = ((2 * y * CELL + 2 * x) * 4) as usize;
                        let p = &pic.pixels[s..s + 4];
                        sheet.put(
                            (cx + j as u32 * half + x) as i32,
                            (cy + 14 + y) as i32,
                            [p[0], p[1], p[2], 255],
                        );
                    }
                }
            }
            sheet.text(cx as i32 + 2, cy as i32 + 3, 1, stem, [255, 255, 0, 255]);
        }
        std::fs::write(
            out.join(format!("census_{k:02}.png")),
            sheet.to_png().unwrap(),
        )
        .unwrap();
    }
}

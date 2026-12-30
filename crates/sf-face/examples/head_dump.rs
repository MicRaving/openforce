// SPDX-License-Identifier: GPL-3.0-or-later
//! Dump a head asset's parts: per primitive its part, vertex count, colour factor and the mean
//! colour of its base texture where its UVs fall (facelock63: what colour an eye is drawn).
//! `head_dump <gamedata> stem...`; with no stem, lists the heads. A tool, not a gate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_face::library::{face_sources, read_face_file};
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let gamedata = PathBuf::from(args.next().expect("head_dump <gamedata> stem..."));
    let sources = face_sources(&gamedata);
    let stems: Vec<String> = args.collect();
    if stems.is_empty() {
        for n in sources.names_under("faces/heads/") {
            println!("{n}");
        }
        return;
    }
    for stem in stems {
        let Some(bytes) = read_face_file(&sources, &format!("heads/{stem}.glb")) else {
            println!("== {stem}: no head");
            continue;
        };
        let asset = sf_face::head_asset::read_glb(&bytes).unwrap();
        println!(
            "== {stem}: host {}, {} primitives, {} textures, hide {:?}",
            asset.host,
            asset.primitives.len(),
            asset.textures.len(),
            match &asset.hide {
                sf_face::head_asset::Hide::HeadWeight(w) => format!("weight {w}"),
                sf_face::head_asset::Hide::Triangles { ranges, .. } =>
                    format!("{} ranges", ranges.len()),
            }
        );
        let out = std::env::var_os("HEAD_DUMP_PNG").map(PathBuf::from);
        for (i, t) in asset.textures.iter().enumerate() {
            println!("   texture {}x{}", t.width, t.height);
            if let Some(dir) = out.as_ref() {
                std::fs::create_dir_all(dir).unwrap();
                let file = std::fs::File::create(dir.join(format!("{stem}_{i}.png"))).unwrap();
                let mut enc = png::Encoder::new(std::io::BufWriter::new(file), t.width, t.height);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                enc.write_header()
                    .unwrap()
                    .write_image_data(&t.rgba)
                    .unwrap();
            }
        }
        for p in &asset.primitives {
            let mut mean = [0.0f64; 3];
            let mut n = 0usize;
            if let Some(t) = p.base_colour.and_then(|i| asset.textures.get(i)) {
                for uv in &p.uvs {
                    let x = ((uv[0].rem_euclid(1.0)) * t.width as f32) as usize % t.width as usize;
                    let y =
                        ((uv[1].rem_euclid(1.0)) * t.height as f32) as usize % t.height as usize;
                    let o = (y * t.width as usize + x) * 4;
                    for (c, m) in mean.iter_mut().enumerate() {
                        *m += f64::from(t.rgba[o + c]);
                    }
                    n += 1;
                }
            }
            if n > 0 {
                for m in &mut mean {
                    *m /= n as f64;
                }
            }
            let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
            for q in &p.positions {
                for a in 0..3 {
                    lo[a] = lo[a].min(q[a]);
                    hi[a] = hi[a].max(q[a]);
                }
            }
            println!(
                "   {:?}: {} verts, tex {:?}, factor {:?}, mean texel at verts {:.0?}, box {:.3?}..{:.3?}",
                p.part,
                p.positions.len(),
                p.base_colour,
                p.colour_factor,
                mean,
                lo,
                hi
            );
        }
    }
}

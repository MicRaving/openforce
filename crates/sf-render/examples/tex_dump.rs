// SPDX-License-Identifier: GPL-3.0-or-later
//! `tex_dump <out_dir> <texture>...`: decode `.dds`/`.tga` files with `sf-image` and write each
//! as a PNG (colour, and the alpha as grey when the texture has any), printing its size, format,
//! faces and mean colour. A research aid (RENDER-01-04/11), not a gate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_render::gpu::Frame;
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = PathBuf::from(args.first().expect("out_dir"));
    std::fs::create_dir_all(&out).unwrap();
    for path in args.iter().skip(1) {
        let bytes = std::fs::read(path).unwrap();
        let image = match sf_image::decode(&bytes) {
            Ok(i) => i,
            Err(e) => {
                println!("{path}: {e}");
                continue;
            }
        };
        let n = (image.width * image.height) as usize;
        let mut sum = [0u64; 4];
        for px in image.pixels.as_chunks::<4>().0 {
            for c in 0..4 {
                sum[c] += u64::from(px[c]);
            }
        }
        let mean: Vec<u64> = sum.iter().map(|s| s / n.max(1) as u64).collect();
        println!(
            "{path}: {}x{} {:?} faces {} mips {} mean {:?}",
            image.width, image.height, image.format, image.faces, image.mip_levels, mean
        );
        let stem = std::path::Path::new(path)
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let frame = Frame {
            width: image.width,
            height: image.height,
            rgba8: image
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
        };
        sf_render::write_png(&out.join(format!("{stem}.png")), &frame).unwrap();
        if image.pixels.as_chunks::<4>().0.iter().any(|p| p[3] != 255) {
            let alpha = Frame {
                width: image.width,
                height: image.height,
                rgba8: image
                    .pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|p| [p[3], p[3], p[3], 255])
                    .collect(),
            };
            sf_render::write_png(&out.join(format!("{stem}_alpha.png")), &alpha).unwrap();
        }
    }
}

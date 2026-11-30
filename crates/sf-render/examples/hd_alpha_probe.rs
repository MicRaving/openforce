// SPDX-License-Identifier: GPL-3.0-or-later
//! Decode a converted ktx2's mip 0 and report its alpha by 64-texel column band (the strip
//! atlas's quarters), plus row 128's samples - against the same measures of the PNG source
//! (taken outside). `hd_alpha_probe <file.ktx2>` (a tool, not a gate).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

fn main() {
    let path = std::env::args().nth(1).expect("a ktx2 path");
    let bytes = std::fs::read(&path).expect("read");
    let image = sf_image::ktx2::Ktx2Image::parse(&bytes).expect("ktx2");
    let decoded = image.into_block_image().decode_mip0().expect("decode");
    let (w, h) = (decoded.width as usize, decoded.height as usize);
    println!("{path}: {w}x{h} format {:?}", decoded.format);
    let px = &decoded.pixels;
    let at = |x: usize, y: usize| px[(y * w + x) * 4 + 3];
    for band in 0..(w / 64).max(1) {
        let mut sum = 0u64;
        let mut n = 0u64;
        for x in (band * 64)..((band + 1) * 64).min(w) {
            for y in (0..h).step_by(4) {
                sum += u64::from(at(x, y));
                n += 1;
            }
        }
        println!("band {band}: mean alpha {:.1}", sum as f64 / n as f64);
    }
    let row = h / 2;
    let samples: Vec<String> = (0..w)
        .step_by(w / 16)
        .map(|x| at(x, row).to_string())
        .collect();
    println!("row {row}: {}", samples.join(","));
}

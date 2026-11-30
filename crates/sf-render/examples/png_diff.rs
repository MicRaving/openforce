// SPDX-License-Identifier: GPL-3.0-or-later
//! Pixel diff of two captures, and of a third against the first outside the noise region the
//! first two show (ours, perf5-r41; `docs/spec/PERF-01.md` J16-10): the pinned stress captures of
//! the same binary twice differ already (water band, foliage), so "unchanged" means "nothing new
//! outside that region".
//!
//! `png_diff A.png B.png [C.png]`: prints A vs B (pixels differing, max channel delta); with C,
//! A vs C, and the pixels of A vs C that differ outside A vs B's mask dilated by 3 px.

#![allow(clippy::indexing_slicing)]

use std::fs::File;

fn load(path: &str) -> Result<(u32, u32, Vec<u8>), String> {
    let decoder = png::Decoder::new(std::io::BufReader::new(
        File::open(path).map_err(|e| format!("{path}: {e}"))?,
    ));
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; reader.output_buffer_size().ok_or("size")?];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let channels = match info.color_type {
        png::ColorType::Rgba => 4,
        png::ColorType::Rgb => 3,
        other => return Err(format!("{path}: unsupported {other:?}")),
    };
    let mut rgba = Vec::with_capacity((info.width * info.height * 4) as usize);
    for px in buf[..info.buffer_size()].chunks(channels) {
        rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
    }
    Ok((info.width, info.height, rgba))
}

/// (differing pixels, max channel delta, mask of differing pixels).
fn diff(a: &[u8], b: &[u8]) -> (usize, u8, Vec<bool>) {
    let mut count = 0;
    let mut max = 0u8;
    let mut mask = Vec::with_capacity(a.len() / 4);
    for (p, q) in a.chunks(4).zip(b.chunks(4)) {
        let d = (0..3).map(|i| p[i].abs_diff(q[i])).max().unwrap_or(0);
        if d > 0 {
            count += 1;
            max = max.max(d);
        }
        mask.push(d > 0);
    }
    (count, max, mask)
}

fn dilate(mask: &[bool], w: usize, h: usize, r: usize) -> Vec<bool> {
    let mut out = vec![false; mask.len()];
    for y in 0..h {
        for x in 0..w {
            if mask[y * w + x] {
                for yy in y.saturating_sub(r)..=(y + r).min(h - 1) {
                    for xx in x.saturating_sub(r)..=(x + r).min(w - 1) {
                        out[yy * w + xx] = true;
                    }
                }
            }
        }
    }
    out
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (w, h, a) = load(args.first().ok_or("A.png")?)?;
    let (_, _, b) = load(args.get(1).ok_or("B.png")?)?;
    let (n, max, noise) = diff(&a, &b);
    println!(
        "A vs B: {n} px ({:.3} %), max channel delta {max}",
        100.0 * n as f64 / (w * h) as f64
    );
    if let Some(path) = args.get(2) {
        let (_, _, c) = load(path)?;
        let (n, max, changed) = diff(&a, &c);
        println!(
            "A vs C: {n} px ({:.3} %), max channel delta {max}",
            100.0 * n as f64 / (w * h) as f64
        );
        let region = dilate(&noise, w as usize, h as usize, 3);
        let mut outside = 0;
        let mut outside_max = 0u8;
        for (i, (changed, in_region)) in changed.iter().zip(&region).enumerate() {
            if *changed && !*in_region {
                outside += 1;
                for k in 0..3 {
                    outside_max = outside_max.max(a[i * 4 + k].abs_diff(c[i * 4 + k]));
                }
            }
        }
        println!(
            "A vs C outside A vs B's region (dilated 3 px): {outside} px, max channel delta {outside_max}"
        );
    }
    Ok(())
}

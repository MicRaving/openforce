// SPDX-License-Identifier: GPL-3.0-or-later
//! Luminance of a capture's ground, row band by row band (ours, decal-r45): the decal proof
//! measures the ground inside a decal against the ground beside it on the same rows.
//!
//! `png_bands A.png [B.png ...] [--rows y0:y1 ...] [--step n]`: for each image and each row band,
//! prints the mean luma of each `step`-pixel column block (default 192 px = 20 blocks over 3840).
//! Luma is the Rec. 601 weighting of the three channels, 0..255.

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

fn main() {
    let mut args = std::env::args().skip(1);
    let mut images: Vec<String> = Vec::new();
    let mut bands: Vec<(u32, u32)> = Vec::new();
    let mut step = 192u32;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--rows" => {
                let Some(spec) = args.next() else {
                    eprintln!("--rows wants y0:y1");
                    return;
                };
                let Some((a, b)) = spec.split_once(':') else {
                    eprintln!("--rows wants y0:y1");
                    return;
                };
                match (a.parse::<u32>(), b.parse::<u32>()) {
                    (Ok(a), Ok(b)) => bands.push((a, b)),
                    _ => {
                        eprintln!("--rows wants y0:y1");
                        return;
                    }
                }
            }
            "--step" => {
                let Some(spec) = args.next() else {
                    eprintln!("--step wants a width");
                    return;
                };
                match spec.parse::<u32>() {
                    Ok(s) if s > 0 => step = s,
                    _ => {
                        eprintln!("--step wants a width");
                        return;
                    }
                }
            }
            other => images.push(other.to_string()),
        }
    }
    if bands.is_empty() {
        bands.push((0, u32::MAX));
    }
    for path in &images {
        let (w, h, px) = match load(path) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("{e}");
                return;
            }
        };
        let name = std::path::Path::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone());
        println!("{name} {w}x{h}");
        for &(y0, y1) in &bands {
            let y0 = y0.min(h.saturating_sub(1));
            let y1 = y1.min(h);
            if y1 <= y0 {
                continue;
            }
            let blocks = w.div_ceil(step);
            let mut sums = vec![0f64; blocks as usize];
            let mut counts = vec![0f64; blocks as usize];
            for y in y0..y1 {
                for x in 0..w {
                    let i = ((y * w + x) * 4) as usize;
                    let luma = 0.299 * f64::from(px[i])
                        + 0.587 * f64::from(px[i + 1])
                        + 0.114 * f64::from(px[i + 2]);
                    let b = (x / step) as usize;
                    sums[b] += luma;
                    counts[b] += 1.0;
                }
            }
            let means: Vec<String> = sums
                .iter()
                .zip(&counts)
                .map(|(s, c)| {
                    if *c > 0.0 {
                        format!("{:.0}", s / c)
                    } else {
                        "-".to_string()
                    }
                })
                .collect();
            println!(
                "  rows {y0}..{y1} (x blocks of {step}): {}",
                means.join(" ")
            );
        }
    }
}

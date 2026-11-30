// SPDX-License-Identifier: GPL-3.0-or-later
//! Where two captures differ, and what a rectangle of one holds (PERF-01-RAM's picture checks).
//!
//! `png_region A.png B.png [cols]`: the differing share, the max channel delta, the bounding
//! box, and a `cols` x `cols` grid of the differing share per cell.
//!
//! `png_region --rect X Y W H IMAGE.png`: the rectangle's mean luma and its luma standard
//! deviation (a portrait that is not flat, a minimap that is not black).

#![allow(clippy::indexing_slicing, clippy::unwrap_used)]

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
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--rect") {
        let num = |i: usize| args.get(i).and_then(|v| v.parse::<u32>().ok()).unwrap();
        let (x, y, w, h) = (num(1), num(2), num(3), num(4));
        let (iw, ih, px) = load(&args[5]).unwrap();
        let mut sum = 0f64;
        let mut sum2 = 0f64;
        let mut n = 0f64;
        let mut max = 0u8;
        for yy in y..(y + h).min(ih) {
            for xx in x..(x + w).min(iw) {
                let at = ((yy * iw + xx) * 4) as usize;
                let l = (0.2126 * f64::from(px[at])
                    + 0.7152 * f64::from(px[at + 1])
                    + 0.0722 * f64::from(px[at + 2]))
                    / 255.0;
                sum += l;
                sum2 += l * l;
                n += 1.0;
                max = max.max(px[at]).max(px[at + 1]).max(px[at + 2]);
            }
        }
        let mean = sum / n.max(1.0);
        let std = (sum2 / n.max(1.0) - mean * mean).max(0.0).sqrt();
        println!(
            "{} rect {x},{y} {w}x{h}: mean luma {mean:.4}, stddev {std:.4}, max channel {max}",
            args[5]
        );
        return;
    }
    let (w, h, a) = load(&args[0]).unwrap();
    let (w2, h2, b) = load(&args[1]).unwrap();
    assert_eq!((w, h), (w2, h2), "different sizes");
    let cols: u32 = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(16);
    let mut count = 0usize;
    let mut max = 0u8;
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    let mut cells = vec![0usize; (cols * cols) as usize];
    for y in 0..h {
        for x in 0..w {
            let at = ((y * w + x) * 4) as usize;
            let d = (0..3)
                .map(|i| a[at + i].abs_diff(b[at + i]))
                .max()
                .unwrap_or(0);
            if d > 0 {
                count += 1;
                max = max.max(d);
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
                let cx = (x * cols / w).min(cols - 1);
                let cy = (y * cols / h).min(cols - 1);
                cells[(cy * cols + cx) as usize] += 1;
            }
        }
    }
    let total = (w * h) as f64;
    println!(
        "{}x{}: {} px differ ({:.3} %), max channel delta {max}, box ({x0},{y0})..({x1},{y1})",
        w,
        h,
        count,
        100.0 * count as f64 / total
    );
    let cell_area = (w / cols) as f64 * (h / cols) as f64;
    for cy in 0..cols {
        let row: Vec<String> = (0..cols)
            .map(|cx| {
                let n = cells[(cy * cols + cx) as usize] as f64;
                format!("{:5.1}", 100.0 * n / cell_area)
            })
            .collect();
        println!("{}", row.join(" "));
    }
}

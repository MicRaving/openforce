// SPDX-License-Identifier: GPL-3.0-or-later
//! A measurement probe for `sf_convert::normal` (not a gate): generate the ground/building normal
//! maps of a game folder, one line per stem, with the time it took.
//!
//! `normal_probe <gamedata> [filter] [limit]`. `SPELLFORCE_INSTALL` is not read.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let root = args.next().expect("gamedata");
    let filter = args.next().unwrap_or_default();
    let limit: usize = args
        .next()
        .and_then(|l| l.parse().ok())
        .unwrap_or(usize::MAX);
    let dir = sf_assets::GamedataDir::at(root);
    let sources = sf_assets::gamedata::source::Sources::for_dir(&dir);
    let mut names: Vec<String> = sources
        .names_under("textures_hd/")
        .into_iter()
        .filter_map(|n| {
            let stem = n
                .strip_prefix("textures_hd/")?
                .strip_suffix(".ktx2")?
                .to_string();
            Some(stem)
        })
        .filter(|s| sf_convert::normal::eligible(s) && s.to_ascii_lowercase().contains(&filter))
        .collect();
    names.sort_unstable();
    names.dedup();
    println!("{} candidate stems", names.len());
    let out = dir.textures_hd_dir();
    std::fs::create_dir_all(&out).unwrap();
    for (i, stem) in names.iter().take(limit).enumerate() {
        let start = Instant::now();
        let t0 = Instant::now();
        let bytes = sources.read(&format!("textures_hd/{stem}.ktx2"));
        let read = t0.elapsed();
        let Some(bytes) = bytes else {
            println!("{stem}: no colour");
            continue;
        };
        let t1 = Instant::now();
        let image = sf_image::ktx2::Ktx2Image::parse_mip0(&bytes)
            .and_then(|k| k.into_block_image().decode_mip0());
        let decoded = t1.elapsed();
        let Ok(image) = image else {
            println!("{stem}: unreadable");
            continue;
        };
        let (w, h) = (image.width, image.height);
        let t2 = Instant::now();
        let painted = sf_convert::normal::painted_lighting(&image.pixels, w, h);
        let flat = !painted && sf_convert::normal::flat_texture(&image.pixels, w, h);
        let analyse = t2.elapsed();
        if painted || flat {
            println!(
                "{stem}: skipped ({}), {w}x{h}, read {read:?} decode {decoded:?} analyse {analyse:?}",
                if painted { "painted" } else { "flat" }
            );
            continue;
        }
        let t3 = Instant::now();
        let normal = sf_convert::normal::normal_ktx2(&image.pixels, w, h, Default::default());
        let encode = t3.elapsed();
        match normal {
            Ok(bytes) => {
                let target = sf_convert::normal::output_stem(stem);
                std::fs::write(out.join(format!("{target}_n.ktx2")), &bytes).unwrap();
                // The tangent tilt the map actually carries (ours, RENDER-01-83): the RMS of the
                // red/green channels in -1..1, i.e. the relief the ground term works with.
                let tangent =
                    sf_convert::normal::normal_rgba(&image.pixels, w, h, Default::default());
                let texels = (tangent.len() / 4).max(1) as f64;
                let mut sum = 0.0f64;
                for t in tangent.as_chunks::<4>().0 {
                    let x = f64::from(t[0]) / 127.5 - 1.0;
                    let y = f64::from(t[1]) / 127.5 - 1.0;
                    sum += x * x + y * y;
                }
                let rms = (sum / texels).sqrt();
                println!(
                    "{}: {w}x{h} {} bytes, tangent RMS {rms:.3}, read {read:?} decode {decoded:?} analyse {analyse:?} encode {encode:?} | total {:?}",
                    stem,
                    bytes.len(),
                    start.elapsed()
                );
            }
            Err(e) => println!("{stem}: {e}"),
        }
        if i + 1 == limit {
            break;
        }
    }
}

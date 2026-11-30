// SPDX-License-Identifier: GPL-3.0-or-later
//! Research probe (decal-r45): dump the material blocks and the textures of the ground-decal
//! meshes the owner's captures show as solid black patches, and measure what each texture's texels
//! would paint under the engine's blend rules.
//!
//!     cargo run -p sf-render --example decal_probe -- <corpus> <mesh-stem>...
//!
//! Prints, per mesh: each submesh's material block bytes that matter (mode `+0x0A`, opacity
//! `+0x0B`, flags `+0x0C`), its texture name, and for that texture (shipped `.dds` and the
//! curated HD copy when present) the texel statistics: the mean RGBA of the drawn texels, the
//! mean of the alpha-weighted colour, and the mean alpha.
#![allow(clippy::indexing_slicing, clippy::unwrap_used, clippy::expect_used)]

use sf_assets::msb::MsbDocument;
use std::path::{Path, PathBuf};

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(corpus) = args.next() else {
        eprintln!("usage: decal_probe <corpus> <mesh-stem>...");
        return;
    };
    let corpus = PathBuf::from(corpus);
    for stem in args {
        println!("== {stem}");
        let path = corpus.join("mesh").join(format!("{stem}.msb"));
        let Ok(bytes) = std::fs::read(&path) else {
            println!("   (no file {path:?})");
            continue;
        };
        let Ok(doc) = MsbDocument::parse(&bytes) else {
            println!("   (unparseable)");
            continue;
        };
        println!(
            "   {} submeshes, {} vertices",
            doc.submeshes.len(),
            doc.vertex_count()
        );
        for (i, sm) in doc.submeshes.iter().enumerate() {
            let raw = &sm.material_raw;
            let mode = raw.get(0x0A).copied().unwrap_or(0);
            let opacity = raw.get(0x0B).copied().unwrap_or(255);
            let flags = raw.get(0x0C).copied().unwrap_or(0);
            let name = sm.material_texture_name().unwrap_or_default();
            println!(
                "   [{i}] mode {mode} opacity {opacity} flags {flags:#04x} tex {name:?} verts {}",
                sm.vertices.len()
            );
            let Some(tex) = texture(&corpus, &name) else {
                println!("       (no texture)");
                continue;
            };
            report(&corpus, &name, &tex);
            let hd = hd_texture(&corpus, &name);
            if let Some(hd) = hd {
                println!("       HD copy:");
                report(&corpus, &name, &hd);
            }
        }
    }
}

fn texture(corpus: &Path, name: &str) -> Option<Vec<u8>> {
    for ext in ["dds", "tga"] {
        let p = corpus.join("texture").join(format!("{name}.{ext}"));
        if let Ok(b) = std::fs::read(&p) {
            return Some(b);
        }
    }
    for level in (0..=12).rev() {
        let p = corpus.join("texture").join(format!("{name}_l{level}.dds"));
        if let Ok(b) = std::fs::read(&p) {
            return Some(b);
        }
    }
    None
}

fn hd_texture(corpus: &Path, name: &str) -> Option<Vec<u8>> {
    let p = corpus.join("textures_hd").join(format!("{name}.png"));
    std::fs::read(p).ok()
}

fn report(_corpus: &Path, name: &str, bytes: &[u8]) {
    let Ok(img) = sf_image::decode(bytes) else {
        println!("       {name}: undecodable");
        return;
    };
    let px = &img.pixels;
    let (w, h) = (img.width as usize, img.height as usize);
    let n = w * h;
    let mut sum = [0f64; 4];
    let mut drawn = 0f64;
    let mut opaque = 0usize;
    let mut zero = 0usize;
    let mut faint = 0usize;
    let mut faint_black = 0usize;
    let mut weight_rgb = [0f64; 3];
    let mut weight = 0f64;
    for i in 0..n {
        let p = &px[i * 4..i * 4 + 4];
        let a = f64::from(p[3]);
        for c in 0..4 {
            sum[c] += f64::from(p[c]);
        }
        if p[3] == 0 {
            zero += 1;
        } else {
            drawn += 1.0;
            if p[3] == 255 {
                opaque += 1;
            }
            if p[3] <= 48 {
                faint += 1;
                let luma = (u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])) / 3;
                if luma <= 50 {
                    faint_black += 1;
                }
            }
            for c in 0..3 {
                weight_rgb[c] += f64::from(p[c]) * a;
            }
            weight += a;
        }
    }
    let mean = |c: usize| sum[c] / n as f64;
    let wmean = |c: usize| {
        if weight > 0.0 {
            weight_rgb[c] / weight
        } else {
            0.0
        }
    };
    println!(
        "       {w}x{h}: mean rgba ({:.0},{:.0},{:.0},{:.0}) drawn {:.1}% opaque {:.1}% zero {:.1}% faint {:.1}% faint-black {:.1}% | alpha-weighted rgb ({:.0},{:.0},{:.0})",
        mean(0),
        mean(1),
        mean(2),
        mean(3),
        100.0 * drawn / n as f64,
        100.0 * opaque as f64 / n as f64,
        100.0 * zero as f64 / n as f64,
        100.0 * faint as f64 / n as f64,
        if faint > 0 {
            100.0 * faint_black as f64 / faint as f64
        } else {
            0.0
        },
        wmean(0),
        wmean(1),
        wmean(2),
    );
}

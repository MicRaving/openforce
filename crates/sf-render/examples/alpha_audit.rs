// SPDX-License-Identifier: GPL-3.0-or-later
//! Which materials draw with which blend although their texture carries soft alpha
//! (RENDER-01-03). `alpha_audit [name-filter]` with `SPELLFORCE_INSTALL` and `SPELLFORCE_CORPUS`
//! set. A tool, not a gate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_assets::MsbDocument;
use sf_render::Art;
use std::path::PathBuf;

fn main() {
    let filter = std::env::args().nth(1).unwrap_or_default();
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
    let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").unwrap());
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let mut names: Vec<_> = std::fs::read_dir(corpus.join("mesh"))
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.ends_with(".msb") && n.contains(&filter))
        .collect();
    names.sort();
    let mut seen = std::collections::BTreeSet::new();
    for n in names {
        let Some(bytes) = art.read(&format!("mesh/{n}")) else {
            continue;
        };
        let Ok(doc) = MsbDocument::parse(&bytes) else {
            continue;
        };
        for sm in &doc.submeshes {
            let mode = sm.material_raw.get(0x0A).copied().unwrap_or(0);
            let op = sm.material_raw.get(0x0B).copied().unwrap_or(255);
            let flags = sm.material_raw.get(0x0C).copied().unwrap_or(0);
            let Some(stem) = sm.material_texture_name() else {
                continue;
            };
            let Some(tex) = art.decoded_texture(&stem) else {
                if seen.insert(format!("missing {stem}")) {
                    println!("{n}: MISSING texture {stem:?} mode {mode}");
                }
                continue;
            };
            let Ok(texels) = tex.texels() else {
                continue;
            };
            let (mut z, mut p, mut f) = (0usize, 0usize, 0usize);
            for px in texels.as_chunks::<4>().0.iter() {
                match px[3] {
                    0 => z += 1,
                    255 => f += 1,
                    _ => p += 1,
                }
            }
            let tot = (z + p + f).max(1) as f32;
            let key = format!("{stem} mode {mode} op {op} flags {flags:#x}");
            if mode == 0 && f == 0 && seen.insert(format!("noopaque {key}")) {
                println!(
                    "{n}: NO-OPAQUE-TEXEL {key} alpha0 {:.0}%",
                    z as f32 / tot * 100.0
                );
            }
            if seen.insert(key.clone()) && (z + p) as f32 / tot > 0.01 {
                println!(
                    "{n}: {key}  alpha0 {:.0}% partial {:.0}%",
                    z as f32 / tot * 100.0,
                    p as f32 / tot * 100.0
                );
            }
        }
    }
}

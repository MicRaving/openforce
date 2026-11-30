// SPDX-License-Identifier: GPL-3.0-or-later
//! The unit buttons of the six playable races (`ui_btn_unit_<race>_*`) as the UI draws them: one
//! sheet per race on a magenta ground, so a wrongly cut-out texel shows. The shipped atlas cells
//! are opaque pictures (the cut-out is the mask's job); a texel may only be transparent where the
//! shipped atlas says so. Needs `SPELLFORCE_CORPUS`; skips without it. `SF_UI_OUT` names the PNG
//! directory.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_render::hud::Surface;
use sf_ui::skin::Skin;
use sf_ui::{AssetLoader, DirSource};

const RACES: [&str; 6] = ["human", "elf", "dwarf", "orc", "troll", "darkelf"];
const CELL: u32 = 72;
const COLUMNS: u32 = 14;

/// The mesh names `ui_btn_unit_<race>_*.msb` of one race, sorted.
fn race_meshes(corpus: &std::path::Path, race: &str) -> Vec<String> {
    let prefix = format!("ui_btn_unit_{race}_");
    let mut out: Vec<String> = std::fs::read_dir(corpus.join("mesh"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with(&prefix) && n.ends_with(".msb"))
        .collect();
    out.sort();
    out
}

/// Every texel of the skin's first quad, sampled at its own pixel grid: `(w, h, rgba)`.
fn texels(skin: &Skin) -> (u32, u32, Vec<[u8; 4]>) {
    let q = &skin.quads()[0];
    let (x0, x1, y0, y1) = q.pixel_span();
    let (w, h) = ((x1 - x0).max(1) as u32, (y1 - y0).max(1) as u32);
    let tex = q.texture.as_deref().unwrap();
    let mut out = Vec::new();
    for py in 0..h {
        for px in 0..w {
            let u = q.u0 + (px as f32 + 0.5) / w as f32 * (q.u1 - q.u0);
            let v = q.v0 + (py as f32 + 0.5) / h as f32 * (q.v1 - q.v0);
            out.push(tex.sample(u, v));
        }
    }
    (w, h, out)
}

#[test]
fn the_unit_buttons_of_every_race_keep_their_shipped_alpha() {
    let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
    else {
        return;
    };
    let mut loader = AssetLoader::new(DirSource::new(&corpus));
    let out = std::env::var_os("SF_UI_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("sf-ui-out"));
    std::fs::create_dir_all(&out).unwrap();
    let mut worst = 0usize;
    for race in RACES {
        let names = race_meshes(&corpus, race);
        assert!(!names.is_empty(), "no unit buttons for {race}");
        let rows = (names.len() as u32).div_ceil(COLUMNS);
        let mut sheet = Surface::new(COLUMNS * CELL, rows * CELL).unwrap();
        sheet.fill([255, 0, 255, 255]);
        for (i, name) in names.iter().enumerate() {
            let skin = Skin::load(&mut loader, name).unwrap();
            let raw = texels(&skin);
            let shown = texels(&skin.cropped());
            assert_eq!((raw.0, raw.1), (shown.0, shown.1));
            // The shipped atlas is the reference: a texel the picture shows opaque must show opaque.
            let lost = raw
                .2
                .iter()
                .zip(&shown.2)
                .filter(|(r, s)| r[3] == 255 && s[3] < 255)
                .count();
            worst = worst.max(lost);
            if lost > 0 {
                eprintln!("{name}: {lost} opaque texels cut out");
            }
            let (ox, oy) = (
                (i as u32 % COLUMNS) * CELL + 4,
                (i as u32 / COLUMNS) * CELL + 4,
            );
            for (k, t) in shown.2.iter().enumerate() {
                let (x, y) = (k as u32 % shown.0, k as u32 / shown.0);
                sheet.blend(ox + x, oy + y, *t);
            }
        }
        sf_render::write_png(
            &out.join(format!("unit_buttons_{race}.png")),
            &sheet.into_frame(),
        )
        .unwrap();
    }
    assert_eq!(worst, 0, "a unit button lost opaque texels to a colour key");
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The level bar's fill against the real frame art: cut to the rounded trough at 0, a sliver,
//! half and full. Needs `SPELLFORCE_CORPUS`; skips without it. Set `XPBAR_DUMP` to a directory to
//! write each level as raw RGBA (`bar_<percent>.rgba`, 198 x 30) for looking at.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use sf_render::hud::{Rect, Surface};
use sf_ui::barfill::{filled_columns, trough_of_skin};
use sf_ui::{AssetLoader, DirSource, Skin};

#[test]
fn the_real_fill_follows_the_trough_at_every_level() {
    let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty()) else {
        return;
    };
    let mut loader = AssetLoader::new(DirSource::new(&corpus));
    let Ok(frame) = Skin::load(&mut loader, "ui_cnt_charinfo_xpbar_border") else {
        return;
    };
    let Ok(fill) = Skin::load(&mut loader, "ui_cnt_charinfo_xpbar_bar") else {
        return;
    };
    let trough = trough_of_skin(&frame, frame.size(), (33, 289, 198, 30)).unwrap();
    let (w, h) = (198u32, 30u32);
    let covered = |x: u32, y: u32| trough.coverage(x, y, w, h) > 0;
    // The pocket is a real shape: its centre is in, the four corners of the rectangle are out.
    assert!(covered(99, 15));
    for (x, y) in [(0, 0), (197, 0), (0, 29), (197, 29)] {
        assert!(!covered(x, y), "corner ({x}, {y}) is outside the trough");
    }
    for (done, span) in [(0u32, 30u32), (1, 30), (15, 30), (30, 30)] {
        let cols = filled_columns(w, done, span);
        let mut s = Surface::new(w, h).unwrap();
        trough.paint(&mut s, (0, 0, w as i32, h as i32), &|scratch| {
            scratch.set_clip(Some(Rect::new(0, 0, cols.max(1), h)));
            if cols > 0 {
                fill.draw_into(scratch, 0, 0, w as i32, h as i32);
            }
        });
        let mut lit = 0;
        for y in 0..h {
            for x in 0..w {
                let on = s.pixel(x, y).is_some_and(|p| p[3] > 0);
                assert_eq!(
                    on,
                    cols > 0 && x < cols && covered(x, y),
                    "{done}/{span} ({x},{y})"
                );
                lit += u32::from(on);
            }
        }
        assert_eq!(lit == 0, done == 0);
        if let Some(dir) = std::env::var_os("XPBAR_DUMP") {
            let mut raw = Vec::new();
            for y in 0..h {
                for x in 0..w {
                    raw.extend_from_slice(&s.pixel(x, y).unwrap());
                }
            }
            let pct = done * 100 / span;
            std::fs::write(
                std::path::Path::new(&dir).join(format!("bar_{pct}.rgba")),
                raw,
            )
            .unwrap();
        }
    }
}

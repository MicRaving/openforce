// SPDX-License-Identifier: GPL-3.0-or-later
//! The minimap's unit points (`ui_oth_minimap_dot_*` and their outlines) as the HUD cuts them for a
//! scaled window (minimap40: "a black seam around unit points"). The body is a two-texel
//! coloured core in a transparent border, the outline an opaque black disc under it. The old cut
//! used the area tap (each texel spread over two), which ate the core down to one pixel and left
//! its edge pixels half transparent: blended over the black outline they read as a dark ring. The
//! cut now is one premultiplied bilinear tap: every pixel the body covers keeps the tint's colour
//! (a transparent texel's black never mixes in), only its alpha falls off at the edge, and the
//! core still reaches full coverage. Needs `SPELLFORCE_CORPUS` (the shipped-art test skips
//! without it); the synthetic HD-sheet test runs always.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_ui::skin::Skin;
use sf_ui::{AssetLoader, DirSource, UiScale};

const TINT: [u8; 3] = [75, 149, 192];

fn corpus() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// The pixel box a skin's first quad scales to at `scale`, placed at the origin.
fn box_of(skin: &Skin, scale: UiScale) -> (i32, i32) {
    let (x0, x1, y0, y1) = skin.quads()[0].pixel_span();
    (scale.x(x1) - scale.x(x0), scale.y(y1) - scale.y(y0))
}

/// What every body texel must satisfy: where it covers anything its colour is the tint exactly
/// (no dark mix from the transparent texels), and the body still reaches strong coverage (alpha 190+).
fn check_body(texels: &[[u8; 4]], what: &str) {
    let mut full = 0;
    for t in texels {
        if t[3] > 0 {
            for (c, want) in t.iter().zip(TINT) {
                // Rounding of the premultiplied divide: one step either way.
                let want_white = u16::from(255u8) * u16::from(want) / 255;
                assert!(
                    (i32::from(*c) - i32::from(want_white as u8)).abs() <= 1,
                    "{what}: a covered texel {t:?} is not the tint {TINT:?} (a dark bleed)"
                );
            }
        }
        if t[3] >= 190 {
            full += 1;
        }
    }
    assert!(full >= 1, "{what}: the body never reaches strong coverage (the hero and avatar rings are one texel wide: a bilinear tap may land between pixels)");
}

#[test]
fn the_dot_bodies_keep_their_colour_at_every_window_scale() {
    let Some(corpus) = corpus() else {
        return;
    };
    let mut loader = AssetLoader::new(DirSource::new(&corpus));
    for name in ["unit", "building", "avatar", "hero"] {
        let body = Skin::load(&mut loader, &format!("ui_oth_minimap_dot_{name}")).unwrap();
        for scale in [
            UiScale::filling(1280, 720),
            UiScale::filling(1920, 1080),
            UiScale::filling(2560, 1440),
            UiScale::filling(3840, 2160),
        ] {
            let (cols, rows) = box_of(&body, scale);
            let texels = body
                .sprite_texels(0, cols, rows, !scale.is_identity(), TINT)
                .unwrap();
            check_body(&texels, &format!("{name} at {scale:?}"));
        }
    }
}

#[test]
fn the_old_area_tap_is_what_darkened_the_unit_dot_at_1280() {
    let Some(corpus) = corpus() else {
        return;
    };
    let mut loader = AssetLoader::new(DirSource::new(&corpus));
    let body = Skin::load(&mut loader, "ui_oth_minimap_dot_unit").unwrap();
    let scale = UiScale::filling(1280, 720);
    let (cols, rows) = box_of(&body, scale);
    let count = |texels: Vec<[u8; 4]>| texels.iter().filter(|t| t[3] == 255).count();
    let area = count(body.quad_texels(0, cols, rows, true, TINT).unwrap());
    let sprite = count(body.sprite_texels(0, cols, rows, true, TINT).unwrap());
    assert!(
        sprite > area,
        "the sprite cut keeps more of the opaque core ({sprite}) than the area tap ({area})"
    );
}

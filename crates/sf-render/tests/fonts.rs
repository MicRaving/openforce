// SPDX-License-Identifier: GPL-3.0-or-later
//! Text measurement against the shipped font tables (WP-13 / M12).
//!
//! The faces are `font_*.tga` sheets under `<corpus>\texture`; `AGENTS.md`, rule "Never commit game data" makes the
//! corpus read-only and uncommitted, so every test here **skips** when `SPELLFORCE_CORPUS` is
//! unset or not a directory. The pinned numbers below are the measurement in
//! `evidence/wave-y-13-fonts.md`; a change in any of them is a change in what the data says and
//! must be justified there, not absorbed here.
//!
//! The tests are built so that a wrong rule fails them:
//!
//! * [`the_ten_pixel_face_measures_a_known_string`] pins widths measured independently by the
//!   probe in the evidence file (a second implementation over the raw `.tga` bytes);
//! * [`the_three_variants_of_one_face_agree`] would fail for an ink-width rule, because the
//!   outline face paints a pixel wider than the plain one on every glyph;
//! * [`a_planted_extra_pixel_of_advance_breaks_the_reference`] re-measures a real sheet with
//!   every bar one texel longer — a check that cannot fail is not a check (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf_render::font::{BarRow, FontTable, GLYPHS};

/// Where the corpus lives, or `None` when this machine has none.
fn corpus_root() -> Option<PathBuf> {
    let root = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    root.is_dir().then_some(root)
}

/// One sheet's bytes, or `None` when the corpus or the file is absent.
fn sheet(name: &str) -> Option<Vec<u8>> {
    let path = corpus_root()?.join("texture").join(name);
    std::fs::read(path).ok()
}

/// A face from the corpus, or `None` to skip.
fn face(name: &str) -> Option<FontTable> {
    let bytes = sheet(name)?;
    Some(
        FontTable::from_tga(&bytes)
            .unwrap_or_else(|problem| panic!("{name} should read as a font table: {problem}")),
    )
}

/// Every `font_*.tga` directly under `texture`, in a deterministic order.
fn sheets(root: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(root.join("texture"))
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with("font_") && name.ends_with(".tga"))
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

#[test]
fn the_ten_pixel_face_measures_a_known_string() {
    let Some(table) = face("font_fonttable_0512_10px_l9.tga") else {
        eprintln!("skip: no corpus");
        return;
    };
    assert_eq!(table.sheet(), 512);
    assert_eq!(table.cell(), 32);
    assert_eq!(table.bar_row(), BarRow::BandLast);
    assert_eq!(table.present(), 195);
    assert_eq!(table.line_height(), 16);
    // The layout numbers, from the engine's own builder and text loop: the bar is on the band's
    // last row (31 of the 32-texel band) and that row is both the pen's row and the line step.
    assert_eq!(table.baseline_row(), 31);
    assert_eq!(table.line_step(), 31);
    // The step is *not* the ink extent: 16 is the painted height, 31 the distance to the next
    // line. A layout that used the extent would put two lines 16 texels apart instead of 31.
    assert_ne!(u32::from(table.line_step()), u32::from(table.line_height()));

    // The reference: the same numbers the independent probe in the evidence file measured from
    // the raw `.tga` bytes, glyph by glyph.
    let spellforce = table.measure(b"SpellForce");
    assert_eq!(spellforce.width, 62);
    assert_eq!(spellforce.glyphs, 10);
    assert_eq!(spellforce.fallbacks, 0);
    // A two-line block at this face: one ink extent plus one step.
    assert_eq!(spellforce.block_height(2), 16 + 31);
    assert_eq!(table.measure(b"The Order of Dawn").width, 118);
    assert_eq!(table.measure(b"Hello").width, 29);
    assert_eq!(table.measure(b" ").width, 5);
    assert_eq!(table.measure(b"").width, 0);
    assert_eq!(table.measure(b"").line_height, 16);

    // A few single glyphs, so a wrong advance cannot hide in a sum.
    for (code, advance) in [
        (b' ', 5u16),
        (b'i', 3),
        (b'W', 12),
        (b'M', 10),
        (b'%', 12),
        (b'|', 2),
    ] {
        let glyph = table.glyph(code).expect("printable ASCII is in the table");
        assert_eq!(glyph.advance, advance, "{} advanced", char::from(code));
    }

    // The ink box is the painted extent, not the advance: 'i' paints 4 texels of a 3-texel
    // advance (the table lets a glyph overhang its own pen).
    let i = table.glyph(b'i').unwrap();
    let ink = i.ink.expect("'i' paints");
    assert_eq!(i.advance, 3);
    assert_eq!(ink.width(), 4);
}

#[test]
fn the_three_variants_of_one_face_agree() {
    let (Some(plain), Some(outline), Some(negative)) = (
        face("font_fonttable_0512_10px_l9.tga"),
        face("font_fonttable_0512_10px_outline_l9.tga"),
        face("font_fonttable_0512_10px_neg_l9.tga"),
    ) else {
        eprintln!("skip: no corpus");
        return;
    };

    // Three different pixel sets, one metric: a rule that read the ink box would make the
    // outline face wider everywhere, because it paints a fringe around every glyph.
    assert_eq!(plain.measure(b"SpellForce").width, 62);
    assert_eq!(outline.measure(b"SpellForce").width, 62);
    assert_eq!(negative.measure(b"SpellForce").width, 62);

    // Glyph for glyph: the faces disagree on exactly one code, and the disagreement is in the
    // bar itself (measured on the row: 8 texels in the plain face, 9 in the outline and the
    // negative — no ink touches that row). Recording it is the point; smoothing it is not.
    let differences = |other: &FontTable| -> Vec<(u8, u16, u16)> {
        let mut out = Vec::new();
        for glyph in plain.glyphs() {
            let counterpart = other.glyph(glyph.code).expect("same code set");
            if counterpart.advance != glyph.advance {
                out.push((glyph.code, glyph.advance, counterpart.advance));
            }
        }
        out
    };
    assert_eq!(differences(&outline), vec![(b'V', 8, 9)]);
    assert_eq!(differences(&negative), vec![(b'V', 8, 9)]);

    // The layout numbers agree too, and this is the test a *one-line* rule cannot pass: the
    // outline paints a 2-texel fringe, so the three variants' ink extents differ (16 / 18 / 16)
    // while their line step and baseline row are the same 31. A line step read from the ink
    // extent would move with the fringe; the engine's own number does not.
    assert_eq!(outline.line_height(), 18);
    assert_eq!(negative.line_height(), 16);
    assert_eq!(plain.line_step(), 31);
    assert_eq!(outline.line_step(), 31);
    assert_eq!(negative.line_step(), 31);
    assert_eq!(plain.baseline_row(), 31);
    assert_eq!(outline.baseline_row(), 31);
    assert_eq!(negative.baseline_row(), 31);
}

#[test]
fn the_debug_face_is_monospaced_where_its_ink_is_not() {
    let Some(table) = face("font_fonttable_0256_07px_debug_l8.tga") else {
        eprintln!("skip: no corpus");
        return;
    };
    // A debug overlay is monospaced by design: its bars carry that, its ink does not. This is
    // the test an ink-width rule cannot pass — 'i' paints 3 texels and still advances 11.
    let mut advances: Vec<u16> = Vec::new();
    let mut ink_widths: Vec<u16> = Vec::new();
    for code in 0x20u8..=0x7e {
        let glyph = table.glyph(code).expect("printable ASCII is in the table");
        advances.push(glyph.advance);
        if let Some(ink) = glyph.ink {
            ink_widths.push(ink.width());
        }
    }
    advances.sort_unstable();
    advances.dedup();
    assert_eq!(advances, vec![10, 11]);
    ink_widths.sort_unstable();
    assert_eq!(ink_widths.first().copied(), Some(3));
    assert!(ink_widths.last().copied().unwrap_or(0) >= 11);
    let i = table.glyph(b'i').unwrap();
    assert_eq!(i.advance, 11);
    assert_eq!(i.ink.map(|ink| ink.width()), Some(3));
    assert_eq!(table.measure(b"SpellForce").width, 110);
}

#[test]
fn an_unknown_glyph_uses_the_stated_fallback() {
    let Some(table) = face("font_fonttable_0512_10px_l9.tga") else {
        eprintln!("skip: no corpus");
        return;
    };
    // 0x7F carries no bar in this face; neither does a scalar above the single-byte range.
    assert!(table.glyph(0x7F).is_none());
    assert!(table.glyph(0x01).is_none());
    let measured = table.measure(b"A\x7f\x01");
    assert_eq!(measured.glyphs, 3);
    assert_eq!(measured.fallbacks, 2);
    assert_eq!(
        measured.width,
        u32::from(table.advance(b'A')) + 2 * u32::from(table.fallback())
    );
    assert_eq!(table.fallback(), 7, "the face's own '?' advance");

    let wide = table.measure_str("A\u{263a}");
    assert_eq!(wide.glyphs, 2);
    assert_eq!(wide.fallbacks, 1);
    assert_eq!(
        wide.width,
        u32::from(table.advance(b'A')) + u32::from(table.fallback())
    );
}

#[test]
fn a_planted_extra_pixel_of_advance_breaks_the_reference() {
    let Some(bytes) = sheet("font_fonttable_0512_10px_l9.tga") else {
        eprintln!("skip: no corpus");
        return;
    };
    let honest = FontTable::from_tga(&bytes).unwrap();
    assert_eq!(honest.measure(b"SpellForce").width, 62);

    // Re-paint the real sheet with every advance one texel longer: the control that proves the
    // measurement comes from the bars.
    let mut image = sf_image::decode_tga(&bytes).unwrap();
    let sheet_side = image.width;
    let cell = sheet_side / 16;
    let mut painted = 0u32;
    for row in 0..14u32 {
        for column in 0..16u32 {
            let code = 0x20 + (row * 16 + column) as u8;
            let Some(glyph) = honest.glyph(code) else {
                continue;
            };
            let x = column * cell + u32::from(glyph.bar_start) + u32::from(glyph.advance);
            let y = row * cell + cell - 1;
            let offset = ((y * sheet_side + x) * 4 + 3) as usize;
            image.pixels[offset] = 255;
            painted += 1;
        }
    }
    assert_eq!(painted, 195);
    let planted = FontTable::from_rgba(image.width, image.height, &image.pixels).unwrap();
    assert_eq!(planted.measure(b"SpellForce").width, 72);
    assert_ne!(
        planted.measure(b"SpellForce"),
        honest.measure(b"SpellForce")
    );
}

#[test]
fn a_planted_bar_row_moves_the_line_step_and_not_the_advance() {
    let Some(bytes) = sheet("font_fonttable_0512_10px_l9.tga") else {
        eprintln!("skip: no corpus");
        return;
    };
    let honest = FontTable::from_tga(&bytes).unwrap();
    assert_eq!(honest.line_step(), 31);
    assert_eq!(honest.baseline_row(), 31);

    // Re-paint the real sheet with every bar one row higher (row 30 instead of 31) and the old
    // bar row cleared. The step must follow the pixels down by one and the advance must not move:
    // the negative control for the rule, on real data.
    let mut image = sf_image::decode_tga(&bytes).unwrap();
    let sheet_side = image.width;
    let cell = sheet_side / 16;
    let mut moved = 0u32;
    for row in 0..14u32 {
        for column in 0..16u32 {
            let code = 0x20 + (row * 16 + column) as u8;
            let Some(glyph) = honest.glyph(code) else {
                continue;
            };
            let old_y = row * cell + cell - 1;
            let new_y = row * cell + cell - 2;
            for x in column * cell..(column + 1) * cell {
                let offset = ((old_y * sheet_side + x) * 4 + 3) as usize;
                image.pixels[offset] = 0;
            }
            let start = column * cell + u32::from(glyph.bar_start);
            for step in 0..u32::from(glyph.advance) {
                let offset = ((new_y * sheet_side + start + step) * 4 + 3) as usize;
                image.pixels[offset] = 255;
            }
            moved += 1;
        }
    }
    assert_eq!(moved, 195);
    let planted = FontTable::from_rgba(image.width, image.height, &image.pixels).unwrap();
    assert_eq!(planted.bar_row(), BarRow::AboveBandLast);
    assert_eq!(planted.baseline_row(), 30);
    assert_eq!(planted.line_step(), 30);
    assert_ne!(planted.line_step(), honest.line_step());
    // Nothing about the advance or the width changed.
    assert_eq!(planted.measure(b"SpellForce").width, 62);
    assert_eq!(planted.measure(b"The Order of Dawn").width, 118);
}

#[test]
fn the_high_bar_faces_step_one_row_less() {
    // Twelve shipped faces paint their advance bar one row **above** the band's last row. Their
    // line step follows the pixels (62 of 64), so a rule that assumed `cell - 1` everywhere would
    // place two lines a texel too far apart on exactly those twelve faces.
    let Some(high) = face("font_fonttable_pl_1024_24px_l10.tga") else {
        eprintln!("skip: no corpus");
        return;
    };
    assert_eq!(high.cell(), 64);
    assert_eq!(high.bar_row(), BarRow::AboveBandLast);
    assert_eq!(high.baseline_row(), 62);
    assert_eq!(high.line_step(), 62);
    let Some(base) = face("font_fonttable_1024_24px_l10.tga") else {
        eprintln!("skip: no corpus");
        return;
    };
    assert_eq!(base.cell(), 64);
    assert_eq!(base.line_step(), 63);
    assert_ne!(base.line_step(), high.line_step());
    // The ink extents are *not* what separates them: the step is.
    assert_eq!(base.line_height(), 51);
    assert_eq!(high.line_height(), 40);
}

#[test]
fn the_census_over_the_shipped_tables() {
    let Some(root) = corpus_root() else {
        eprintln!("skip: no corpus");
        return;
    };
    let mut read = 0usize;
    let mut refused: Vec<String> = Vec::new();
    let mut band_last = 0usize;
    let mut above_last = 0usize;
    let mut cells = 0usize;
    let mut bars = 0usize;
    let mut step_two = 0usize;
    let mut step_one = 0usize;
    let mut step_is_baseline = 0usize;
    for path in sheets(&root) {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("<unnamed>")
            .to_string();
        let bytes = std::fs::read(&path).unwrap();
        match FontTable::from_tga(&bytes) {
            Ok(table) => {
                read += 1;
                match table.bar_row() {
                    BarRow::BandLast => band_last += 1,
                    BarRow::AboveBandLast => above_last += 1,
                }
                cells += GLYPHS;
                bars += usize::from(table.present());
                // Every face in the corpus is square and 16 cells across; the cell is the
                // sheet divided by the grid, so a wrong grid would break this immediately.
                assert_eq!(
                    table.cell(),
                    u16::try_from(table.sheet() / 16).unwrap(),
                    "{name}"
                );
                assert!(table.present() > 0, "{name}");
                // The two layout numbers, read from the pixels: the step is the lowest painted
                // row (which is the bar row on every shipped face), so it is `cell - 1` where the
                // bar sits on the band's last row and `cell - 2` on the twelve that sit higher.
                assert_eq!(
                    table.line_step(),
                    table.baseline_row(),
                    "{name}: the step and the pen row are the same measured row"
                );
                step_is_baseline += 1;
                match table.cell().saturating_sub(table.line_step()) {
                    1 => step_one += 1,
                    2 => step_two += 1,
                    other => panic!("{name}: the step is {} texels from the cell's end", other),
                }
            }
            Err(_) => refused.push(name),
        }
    }

    // 75 `font_*.tga` files ship; 74 are mask tables and one is not (24-bit, no alpha, its
    // grid painted into the picture). Naming it is the point: the reader fails where the data
    // is not a table instead of measuring a square of opaque texels.
    assert_eq!(read + refused.len(), 75);
    assert_eq!(refused, vec!["font_arial_narrow_l8.tga".to_string()]);
    assert_eq!(read, 74);
    assert_eq!(bars, 15_133, "advance bars over the mask tables");
    assert_eq!(cells, 16_576, "cells over the mask tables");
    assert_eq!(band_last, 62);
    assert_eq!(above_last, 12);
    // The layout split, and the claim that makes the step a measurement rather than an
    // assumption: the lowest painted row **is** the bar row, face for face.
    assert_eq!(step_is_baseline, 74, "the step equals the bar row");
    assert_eq!(step_one, 62, "faces whose step is cell - 1");
    assert_eq!(step_two, 12, "faces whose step is cell - 2");
}

#[test]
fn truncated_sheets_never_panic() {
    let Some(bytes) = sheet("font_fonttable_0512_10px_l9.tga") else {
        eprintln!("skip: no corpus");
        return;
    };
    // Untrusted input is the parser's normal state (`AGENTS.md`, rule "No panics on input"): every prefix must end in
    // either a table or an error, never in an abort.
    let mut refused = 0usize;
    for step in 0..64usize {
        let end = bytes.len() * step / 64;
        match FontTable::from_tga(&bytes[..end]) {
            Ok(table) => assert!(table.present() > 0),
            Err(_) => refused += 1,
        }
    }
    assert_eq!(refused, 64, "no prefix of a real sheet is a readable table");
}

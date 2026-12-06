// SPDX-License-Identifier: GPL-3.0-or-later
//! OpenForce's own small bitmap face, drawn in code (our pixels). SpellForce 2's `.dft` fonts are
//! unread, and the first game's sheets come from an install a SpellForce 2 player need not own.
//!
//! Each glyph is a 5 x 7 pattern drawn at twice the size into a 16 x 16 cell, with the advance bar
//! on the cell's last row, which is the layout [`FontAtlas`] measures.

use sf_render::error::R;
use sf_render::hud::FontAtlas;

/// The sheet's side in texels.
const SHEET: usize = 256;
/// One cell's side.
const CELL: usize = 16;
/// The pen advance of every glyph.
pub const ADVANCE: u32 = 12;
/// The height of a glyph's ink.
pub const INK_HEIGHT: u32 = 14;
/// The first code of the sheet.
const FIRST: u8 = 0x20;

/// A glyph: seven rows, bit 4 the left column.
type Rows = [u8; 7];

/// ASCII `0x21..=0x7E` in order.
const ASCII: [Rows; 94] = [
    [4, 4, 4, 4, 4, 0, 4],        // !
    [10, 10, 10, 0, 0, 0, 0],     // "
    [10, 10, 31, 10, 31, 10, 10], // #
    [4, 15, 20, 14, 5, 30, 4],    // $
    [24, 25, 2, 4, 8, 19, 3],     // %
    [12, 18, 20, 8, 21, 18, 13],  // &
    [4, 4, 8, 0, 0, 0, 0],        // '
    [2, 4, 8, 8, 8, 4, 2],        // (
    [8, 4, 2, 2, 2, 4, 8],        // )
    [0, 4, 21, 14, 21, 4, 0],     // *
    [0, 4, 4, 31, 4, 4, 0],       // +
    [0, 0, 0, 0, 12, 4, 8],       // ,
    [0, 0, 0, 31, 0, 0, 0],       // -
    [0, 0, 0, 0, 0, 12, 12],      // .
    [0, 1, 2, 4, 8, 16, 0],       // /
    [14, 17, 19, 21, 25, 17, 14], // 0
    [4, 12, 4, 4, 4, 4, 14],      // 1
    [14, 17, 1, 2, 4, 8, 31],     // 2
    [31, 2, 4, 2, 1, 17, 14],     // 3
    [2, 6, 10, 18, 31, 2, 2],     // 4
    [31, 16, 30, 1, 1, 17, 14],   // 5
    [6, 8, 16, 30, 17, 17, 14],   // 6
    [31, 1, 2, 4, 8, 8, 8],       // 7
    [14, 17, 17, 14, 17, 17, 14], // 8
    [14, 17, 17, 15, 1, 2, 12],   // 9
    [0, 12, 12, 0, 12, 12, 0],    // :
    [0, 12, 12, 0, 12, 4, 8],     // ;
    [2, 4, 8, 16, 8, 4, 2],       // <
    [0, 0, 31, 0, 31, 0, 0],      // =
    [8, 4, 2, 1, 2, 4, 8],        // >
    [14, 17, 1, 2, 4, 0, 4],      // ?
    [14, 17, 1, 13, 21, 21, 14],  // @
    [14, 17, 17, 31, 17, 17, 17], // A
    [30, 17, 17, 30, 17, 17, 30], // B
    [14, 17, 16, 16, 16, 17, 14], // C
    [28, 18, 17, 17, 17, 18, 28], // D
    [31, 16, 16, 30, 16, 16, 31], // E
    [31, 16, 16, 30, 16, 16, 16], // F
    [14, 17, 16, 23, 17, 17, 15], // G
    [17, 17, 17, 31, 17, 17, 17], // H
    [14, 4, 4, 4, 4, 4, 14],      // I
    [7, 2, 2, 2, 2, 18, 12],      // J
    [17, 18, 20, 24, 20, 18, 17], // K
    [16, 16, 16, 16, 16, 16, 31], // L
    [17, 27, 21, 21, 17, 17, 17], // M
    [17, 17, 25, 21, 19, 17, 17], // N
    [14, 17, 17, 17, 17, 17, 14], // O
    [30, 17, 17, 30, 16, 16, 16], // P
    [14, 17, 17, 17, 21, 18, 13], // Q
    [30, 17, 17, 30, 20, 18, 17], // R
    [15, 16, 16, 14, 1, 1, 30],   // S
    [31, 4, 4, 4, 4, 4, 4],       // T
    [17, 17, 17, 17, 17, 17, 14], // U
    [17, 17, 17, 17, 17, 10, 4],  // V
    [17, 17, 17, 21, 21, 21, 10], // W
    [17, 17, 10, 4, 10, 17, 17],  // X
    [17, 17, 17, 10, 4, 4, 4],    // Y
    [31, 1, 2, 4, 8, 16, 31],     // Z
    [14, 8, 8, 8, 8, 8, 14],      // [
    [0, 16, 8, 4, 2, 1, 0],       // backslash
    [14, 2, 2, 2, 2, 2, 14],      // ]
    [4, 10, 17, 0, 0, 0, 0],      // ^
    [0, 0, 0, 0, 0, 0, 31],       // _
    [8, 4, 2, 0, 0, 0, 0],        // `
    [0, 0, 14, 1, 15, 17, 15],    // a
    [16, 16, 22, 25, 17, 17, 30], // b
    [0, 0, 14, 16, 16, 17, 14],   // c
    [1, 1, 13, 19, 17, 17, 15],   // d
    [0, 0, 14, 17, 31, 16, 14],   // e
    [6, 9, 8, 28, 8, 8, 8],       // f
    [0, 15, 17, 17, 15, 1, 14],   // g
    [16, 16, 22, 25, 17, 17, 17], // h
    [4, 0, 12, 4, 4, 4, 14],      // i
    [2, 0, 6, 2, 2, 18, 12],      // j
    [16, 16, 18, 20, 24, 20, 18], // k
    [12, 4, 4, 4, 4, 4, 14],      // l
    [0, 0, 26, 21, 21, 17, 17],   // m
    [0, 0, 22, 25, 17, 17, 17],   // n
    [0, 0, 14, 17, 17, 17, 14],   // o
    [0, 0, 30, 17, 30, 16, 16],   // p
    [0, 0, 13, 19, 15, 1, 1],     // q
    [0, 0, 22, 25, 16, 16, 16],   // r
    [0, 0, 14, 16, 14, 1, 30],    // s
    [8, 8, 28, 8, 8, 9, 6],       // t
    [0, 0, 17, 17, 17, 19, 13],   // u
    [0, 0, 17, 17, 17, 10, 4],    // v
    [0, 0, 17, 17, 21, 21, 10],   // w
    [0, 0, 17, 10, 4, 10, 17],    // x
    [0, 0, 17, 17, 15, 1, 14],    // y
    [0, 0, 31, 2, 4, 8, 31],      // z
    [2, 4, 4, 8, 4, 4, 2],        // {
    [4, 4, 4, 4, 4, 4, 4],        // |
    [8, 4, 4, 2, 4, 4, 8],        // }
    [0, 0, 8, 21, 2, 0, 0],       // ~
];

/// The German letters the shipped dialog lines use, by their code page 1252 byte.
const GERMAN: [(u8, Rows); 7] = [
    (0xC4, [10, 0, 14, 17, 31, 17, 17]),  // A umlaut
    (0xD6, [10, 0, 14, 17, 17, 17, 14]),  // O umlaut
    (0xDC, [10, 0, 17, 17, 17, 17, 14]),  // U umlaut
    (0xDF, [12, 18, 18, 22, 17, 17, 22]), // sharp s
    (0xE4, [10, 0, 14, 1, 15, 17, 15]),   // a umlaut
    (0xF6, [10, 0, 14, 17, 17, 17, 14]),  // o umlaut
    (0xFC, [10, 0, 17, 17, 17, 19, 13]),  // u umlaut
];

/// Whether the face draws a character (a space counts).
#[must_use]
pub fn has_glyph(c: char) -> bool {
    match u32::from(c) {
        0x20..=0x7E => true,
        code => GERMAN.iter().any(|(at, _)| u32::from(*at) == code),
    }
}

/// Text with every character the face lacks replaced by `?`.
#[must_use]
pub fn printable(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            c if has_glyph(c) => c,
            c if c.is_whitespace() => ' ',
            '\u{201C}' | '\u{201D}' | '\u{201E}' => '"',
            '\u{2018}' | '\u{2019}' => '\'',
            '\u{2013}' | '\u{2014}' => '-',
            '\u{2026}' => '.',
            _ => '?',
        })
        .collect()
}

/// The pixels of the sheet, straight RGBA.
fn sheet() -> Vec<u8> {
    let mut pixels = vec![0u8; SHEET * SHEET * 4];
    let mut set = |x: usize, y: usize| {
        if let Some(texel) = pixels.get_mut((y * SHEET + x) * 4..(y * SHEET + x) * 4 + 4) {
            texel.copy_from_slice(&[255; 4]);
        }
    };
    let space: Rows = [0; 7];
    let glyphs = std::iter::once((FIRST, &space))
        .chain((FIRST + 1..).zip(ASCII.iter()))
        .chain(GERMAN.iter().map(|(code, rows)| (*code, rows)));
    for (code, rows) in glyphs {
        let index = usize::from(code.saturating_sub(FIRST));
        let (left, top) = (index % 16 * CELL, index / 16 * CELL);
        for (row, bits) in rows.iter().enumerate() {
            for column in 0..5 {
                if bits & (1 << (4 - column)) != 0 {
                    for dy in 0..2 {
                        for dx in 0..2 {
                            // One texel of margin on the left.
                            set(left + 1 + column * 2 + dx, top + row * 2 + dy);
                        }
                    }
                }
            }
        }
        for x in 0..ADVANCE as usize {
            set(left + x, top + CELL - 1);
        }
    }
    pixels
}

/// The face.
///
/// # Errors
///
/// Only if the sheet built here were refused by the reader.
pub fn atlas() -> R<FontAtlas> {
    FontAtlas::from_rgba("openforce-sf2", SHEET as u32, SHEET as u32, &sheet())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use sf_render::hud::Surface;

    use super::*;

    #[test]
    fn every_glyph_measures_the_fixed_advance() {
        let face = atlas().unwrap();
        for c in (0x20u8..0x7F).map(char::from) {
            assert_eq!(face.text_width(&c.to_string()), ADVANCE, "{c:?}");
        }
        assert_eq!(face.text_width("Realm"), 5 * ADVANCE);
        assert_eq!(face.text_width("\u{e4}\u{df}"), 2 * ADVANCE);
    }

    #[test]
    fn ink_is_painted_and_a_space_paints_none() {
        let face = atlas().unwrap();
        let mut surface = Surface::new(64, 32).unwrap();
        assert_eq!(face.draw_text(&mut surface, 0, 0, " "), 0);
        let painted = face.draw_text(&mut surface, 0, 0, "I");
        // The I pattern has 11 pattern pixels, each 2 x 2.
        assert_eq!(painted, 11 * 4);
        assert_eq!(surface.pixel(0, 0).map(|p| p[3]), Some(0));
        assert_eq!(surface.pixel(3, 0).map(|p| p[3]), Some(255));
    }

    #[test]
    fn unknown_characters_become_question_marks() {
        assert_eq!(printable("W\u{fc}rde\u{2026}\n\u{4e2d}"), "W\u{fc}rde. ?");
        assert!(has_glyph('\u{c4}'));
        assert!(!has_glyph('\u{e9}'));
    }
}

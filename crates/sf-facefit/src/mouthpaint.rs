// SPDX-License-Identifier: GPL-3.0-or-later
//! The painted mouth on the host (FACE-02-31): where the host's paint, seen from the front, has
//! its lip line, its upper and lower vermilion edges and its corners, as [`crate::eyepaint`]
//! reads the painted eye. The reading itself is FACE-01's finder's (`sf_face::landmarks::
//! painted_mouth`), here on the host's full-size paint instead of the finder's small picture.
//! All numbers are **ours**.

use sf_face::landmarks::{painted_mouth, MouthGrid};

/// Sample spacing, head widths (ours: as the eye refine, `features`).
pub const STEP: f32 = 0.004;
/// The window read round the guess: across and up/down, head widths (ours: wider than a mouth
/// and a lip line's search plus both lips and the skin beyond them).
const HALF_ACROSS: f32 = 0.2;
const HALF_UPDOWN: f32 = 0.2;
/// The skin beside the mouth is sampled this far across, head widths (FACE-01's cheek).
const CHEEK: f32 = 0.25;

/// The painted mouth, in head widths from the guess along the face's up and side axes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouthPaint {
    /// The lip line, up from the guess.
    pub line: f32,
    /// The upper vermilion's top edge and the lower's bottom edge, up from the guess.
    pub upper: Option<f32>,
    pub lower: Option<f32>,
    /// The corners' distance from the centre line.
    pub half_width: Option<f32>,
    /// How dark the line is against the skin beside the mouth (luminance).
    pub contrast: f32,
    /// The line is found with contrast; an edge may be missing (`painted_mouth`).
    pub line_found: bool,
    /// Line and both edges found with contrast (`painted_mouth`).
    pub confident: bool,
}

impl MouthPaint {
    /// The lips' landmarks as FACE-02-21 places them: half way from the line to each edge.
    pub fn lips(&self) -> Option<(f32, f32)> {
        Some((
            0.5 * (self.line + self.upper?),
            0.5 * (self.line + self.lower?),
        ))
    }
}

fn luminance(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

/// Read the painted mouth round a guess. `paint(across, up)` is the host's paint seen from the
/// front at that offset from the guess (head widths; `None` off the head), `eye_distance` the
/// distance between the eyes (head widths).
pub fn read(paint: impl Fn(f32, f32) -> Option<[f32; 3]>, eye_distance: f32) -> Option<MouthPaint> {
    let half_cols = (HALF_ACROSS / STEP).round() as usize;
    let half_rows = (HALF_UPDOWN / STEP).round() as usize;
    let (cols, rows) = (2 * half_cols + 1, 2 * half_rows + 1);
    let mut colours = Vec::with_capacity(cols * rows);
    for j in 0..rows {
        let up = (half_rows as f32 - j as f32) * STEP;
        for i in 0..cols {
            colours.push(paint((i as f32 - half_cols as f32) * STEP, up));
        }
    }
    let cheeks: Vec<f32> = [CHEEK, -CHEEK]
        .iter()
        .flat_map(|x| [-0.01f32, 0.0, 0.01].map(|y| paint(*x, y)))
        .flatten()
        .map(luminance)
        .collect();
    if cheeks.is_empty() {
        return None;
    }
    let skin = cheeks.iter().sum::<f32>() / cheeks.len() as f32;
    let grid = MouthGrid {
        cols,
        rows,
        step: STEP,
        colours,
        guess: half_rows,
    };
    let m = painted_mouth(&grid, eye_distance, skin)?;
    let up = |row: usize| (half_rows as f32 - row as f32) * STEP;
    Some(MouthPaint {
        line: up(m.line),
        upper: m.upper.map(up),
        lower: m.lower.map(up),
        half_width: m.half_width.map(|c| c as f32 * STEP),
        contrast: m.contrast,
        line_found: m.line_found,
        confident: m.confident,
    })
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    const SKIN: [f32; 3] = [0.84, 0.62, 0.48];
    const UPPER: [f32; 3] = [0.3, 0.1, 0.07];
    const LINE: [f32; 3] = [0.12, 0.05, 0.03];
    const LOWER: [f32; 3] = [0.7, 0.4, 0.3];
    const OUTLINE: [f32; 3] = [0.3, 0.1, 0.04];

    /// A painted heroine's mouth: dark upper lip 0.04..0, the line at -0.012, a light lower lip
    /// to -0.08, its dark outline to -0.1, corners at +-0.12.
    fn heroine(x: f32, y: f32) -> Option<[f32; 3]> {
        if x.abs() > 0.12 {
            return Some(SKIN);
        }
        Some(match y {
            y if y > 0.04 => SKIN,
            y if y > -0.006 => UPPER,
            y if y > -0.018 => LINE,
            y if y > -0.08 => LOWER,
            y if y > -0.1 => OUTLINE,
            _ => SKIN,
        })
    }

    #[test]
    fn a_dark_upper_lip_does_not_take_the_line() {
        let m = read(heroine, 0.4).expect("a mouth");
        assert!(m.confident, "{m:?}");
        assert!((m.line + 0.012).abs() <= 0.0081, "line {}", m.line);
        let (u, l) = (m.upper.expect("upper"), m.lower.expect("lower"));
        assert!(u > 0.025 && u <= 0.045, "upper edge {u}");
        assert!((-0.105..-0.06).contains(&l), "lower edge {l}");
        let hw = m.half_width.expect("corners");
        assert!((hw - 0.12).abs() < 0.02, "half width {hw}");
    }

    #[test]
    fn skin_without_a_painted_mouth_is_not_confident() {
        let m = read(|_, _| Some(SKIN), 0.45);
        assert!(m.is_none_or(|m| !m.confident));
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The height brushes: raise, lower, smooth, flatten — size and strength, and the cells a stroke
//! touches.
//!
//! # The rule (ours)
//!
//! The engine's own terrain editor (`SpellforceEditor.exe`) is not decoded, so the brush shapes
//! and rates here are **ours**: stated plainly, kept simple and smooth. The 1.52 editor build's
//! height core was checked for EDT-09 and applies a fixed step per height event with no
//! time-scaled rate at all, so there is no original rate to match; ours is the number below,
//! applied with the frame's real elapsed time (never a fixed step per frame).
//!
//! * **Size** is a radius in cells (`BRUSH_MIN_RADIUS..=BRUSH_MAX_RADIUS`). A brush covers every
//!   cell whose centre lies within the radius of the stroke point, with a falloff
//!   `1 - (d / r)²` (a smooth dome: full force at the centre, nothing at the rim).
//! * **Strength** is 0..=1 and scales the rate: raise and lower move a cell by
//!   `strength * RAISE_UNITS_PER_SECOND * dt` height units; smooth moves a cell that fraction of
//!   the way to the mean of its 3x3 neighbourhood; flatten moves it that fraction of the way to
//!   the height the stroke started at.
//! * Every result is rounded and clamped to [`HEIGHT_MIN`]`..=`[`HEIGHT_MAX`] (provisional: the
//!   corpus range, see the module's parent).
//!
//! A stroke is applied in steps (one per frame while the pointer is down, or one per scripted
//! step), and each step returns the cells it changed with their before and after values, so the
//! history can undo a whole drag.

use super::{HEIGHT_MAX, HEIGHT_MIN};

/// The smallest brush radius, cells.
pub const BRUSH_MIN_RADIUS: f32 = 1.0;
/// The largest brush radius, cells.
pub const BRUSH_MAX_RADIUS: f32 = 64.0;
/// The default radius, cells.
pub const DEFAULT_RADIUS: f32 = 8.0;
/// The default strength.
pub const DEFAULT_STRENGTH: f32 = 0.5;
/// Height units a raise brush at full strength moves a cell per second.
pub const RAISE_UNITS_PER_SECOND: f32 = 400.0;
/// The most cells one brush step visits (a 64-cell radius is ~12.9 k cells; the cap keeps a
/// hostile radius from walking the whole map each frame).
pub const MAX_BRUSH_CELLS: usize = 16_384;

/// The brush's mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrushKind {
    Raise,
    Lower,
    Smooth,
    Flatten,
}

impl BrushKind {
    /// The label the panel shows.
    pub fn label(self) -> &'static str {
        match self {
            BrushKind::Raise => "Raise",
            BrushKind::Lower => "Lower",
            BrushKind::Smooth => "Smooth",
            BrushKind::Flatten => "Flatten",
        }
    }

    /// The four modes, in the panel's order.
    pub const ALL: [BrushKind; 4] = [
        BrushKind::Raise,
        BrushKind::Lower,
        BrushKind::Smooth,
        BrushKind::Flatten,
    ];
}

/// The brush's settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Brush {
    pub kind: BrushKind,
    /// Radius in cells.
    pub radius: f32,
    /// 0..=1.
    pub strength: f32,
}

impl Default for Brush {
    fn default() -> Self {
        Self {
            kind: BrushKind::Raise,
            radius: DEFAULT_RADIUS,
            strength: DEFAULT_STRENGTH,
        }
    }
}

/// One cell a brush step changed: where, and its height before and after.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellChange {
    pub x: u16,
    pub y: u16,
    pub before: u16,
    pub after: u16,
}

/// A height field the brush reads and writes: `side` cells a side, row-major.
pub struct Heights<'a> {
    pub side: u16,
    pub values: &'a mut [u16],
}

impl Heights<'_> {
    fn get(&self, x: i32, y: i32) -> Option<u16> {
        if x < 0 || y < 0 || x >= i32::from(self.side) || y >= i32::from(self.side) {
            return None;
        }
        let at = y as usize * usize::from(self.side) + x as usize;
        self.values.get(at).copied()
    }

    fn set(&mut self, x: i32, y: i32, value: u16) {
        if x < 0 || y < 0 || x >= i32::from(self.side) || y >= i32::from(self.side) {
            return;
        }
        let at = y as usize * usize::from(self.side) + x as usize;
        if let Some(slot) = self.values.get_mut(at) {
            *slot = value;
        }
    }
}

/// The cells a brush at `center` touches, with their falloff weight `0..=1`, in raster order.
pub fn cells(center: (f32, f32), radius: f32, side: u16) -> Vec<((u16, u16), f32)> {
    let r = radius.clamp(BRUSH_MIN_RADIUS, BRUSH_MAX_RADIUS);
    let (cx, cy) = center;
    if !cx.is_finite() || !cy.is_finite() {
        return Vec::new();
    }
    let x0 = ((cx - r).floor() as i32).max(0);
    let x1 = ((cx + r).ceil() as i32).min(i32::from(side) - 1);
    let y0 = ((cy - r).floor() as i32).max(0);
    let y1 = ((cy + r).ceil() as i32).min(i32::from(side) - 1);
    let mut out = Vec::new();
    for y in y0..=y1 {
        for x in x0..=x1 {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let d = dx.hypot(dy) / r;
            if d > 1.0 {
                continue;
            }
            if out.len() >= MAX_BRUSH_CELLS {
                return out;
            }
            out.push(((x as u16, y as u16), 1.0 - d * d));
        }
    }
    out
}

/// One brush step over `heights`.
///
/// `center` is in cell coordinates (a cell's centre is at `(x + 0.5, y + 0.5)` is **not** used:
/// the editor's picking maps a cell to `(x, y)`, and the brush's dome is centred there).
/// `dt` is the step's time in seconds; `flatten_to` is the height a flatten brush moves towards
/// (the cell's height when the stroke began). Returns the cells that changed.
pub fn apply(
    heights: &mut Heights<'_>,
    brush: Brush,
    center: (f32, f32),
    dt: f32,
    flatten_to: u16,
) -> Vec<CellChange> {
    let strength = brush.strength.clamp(0.0, 1.0);
    let dt = if dt.is_finite() {
        dt.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if strength <= 0.0 || dt <= 0.0 {
        return Vec::new();
    }
    let touched = cells(center, brush.radius, heights.side);
    // The smooth brush reads the field as it was before the step (a simultaneous update).
    let snapshot = touched
        .iter()
        .map(|&((x, y), _)| {
            let mut sum = 0u32;
            let mut n = 0u32;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if let Some(h) = heights.get(i32::from(x) + dx, i32::from(y) + dy) {
                        sum = sum.saturating_add(u32::from(h));
                        n += 1;
                    }
                }
            }
            (sum / n.max(1)) as f32
        })
        .collect::<Vec<_>>();
    let raise = strength * RAISE_UNITS_PER_SECOND * dt;
    let mut out = Vec::new();
    for (i, &((x, y), weight)) in touched.iter().enumerate() {
        let Some(current) = heights.get(i32::from(x), i32::from(y)) else {
            continue;
        };
        let cur = f32::from(current);
        let next = match brush.kind {
            BrushKind::Raise => cur + raise * weight,
            BrushKind::Lower => cur - raise * weight,
            BrushKind::Smooth => {
                let target = snapshot.get(i).copied().unwrap_or(cur);
                cur + (target - cur) * strength * weight
            }
            BrushKind::Flatten => {
                let target = f32::from(flatten_to);
                cur + (target - cur) * strength * weight
            }
        };
        let value = clamp_height(next.round());
        if value != current {
            heights.set(i32::from(x), i32::from(y), value);
            out.push(CellChange {
                x,
                y,
                before: current,
                after: value,
            });
        }
    }
    out
}

/// A computed height, rounded and clamped to the editor's provisional range.
pub fn clamp_height(value: f32) -> u16 {
    if !value.is_finite() {
        return HEIGHT_MIN;
    }
    value
        .round()
        .clamp(f32::from(HEIGHT_MIN), f32::from(HEIGHT_MAX)) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(side: u16, h: u16) -> Vec<u16> {
        vec![h; usize::from(side) * usize::from(side)]
    }

    #[test]
    fn a_raise_stroke_lifts_the_dome_and_leaves_the_rim() {
        let mut field = flat(32, 1000);
        let mut h = Heights {
            side: 32,
            values: &mut field,
        };
        let changes = apply(
            &mut h,
            Brush {
                kind: BrushKind::Raise,
                radius: 4.0,
                strength: 1.0,
            },
            (16.0, 16.0),
            0.1,
            1000,
        );
        assert!(!changes.is_empty());
        let centre = h.get(16, 16).expect("inside");
        assert!(centre > 1000, "the centre rose: {centre}");
        assert_eq!(h.get(0, 0), Some(1000), "far cells are untouched");
        // The dome falls off: a cell at the rim rose less than the centre.
        let rim = h.get(20, 16).expect("inside");
        assert!(rim >= 1000 && rim < centre, "rim {rim} < centre {centre}");
        // The changes carry the before and after values.
        for c in &changes {
            assert_eq!(h.get(i32::from(c.x), i32::from(c.y)), Some(c.after));
            assert_ne!(c.before, c.after);
        }
    }

    #[test]
    fn a_lower_stroke_stops_at_the_floor() {
        let mut field = flat(16, 5);
        let mut h = Heights {
            side: 16,
            values: &mut field,
        };
        for _ in 0..50 {
            apply(
                &mut h,
                Brush {
                    kind: BrushKind::Lower,
                    radius: 6.0,
                    strength: 1.0,
                },
                (8.0, 8.0),
                0.5,
                5,
            );
        }
        // The dome's centre reaches the floor; the rim, where the falloff is zero, keeps its
        // height (a brush is a dome, not a disc).
        assert_eq!(h.get(8, 8), Some(HEIGHT_MIN));
        assert_eq!(h.get(0, 0), Some(5));
    }

    #[test]
    fn a_raise_stroke_stops_at_the_ceiling() {
        let mut field = flat(8, HEIGHT_MAX - 10);
        let mut h = Heights {
            side: 8,
            values: &mut field,
        };
        for _ in 0..50 {
            apply(
                &mut h,
                Brush {
                    kind: BrushKind::Raise,
                    radius: 4.0,
                    strength: 1.0,
                },
                (4.0, 4.0),
                0.5,
                0,
            );
        }
        assert_eq!(
            h.get(4, 4),
            Some(HEIGHT_MAX),
            "the centre stops at the ceiling"
        );
        assert!(field.iter().all(|&v| v <= HEIGHT_MAX));
    }

    #[test]
    fn smooth_eases_a_spike_towards_its_neighbours() {
        let mut field = flat(16, 1000);
        field[8 * 16 + 8] = 5000;
        let mut h = Heights {
            side: 16,
            values: &mut field,
        };
        apply(
            &mut h,
            Brush {
                kind: BrushKind::Smooth,
                radius: 3.0,
                strength: 0.5,
            },
            (8.0, 8.0),
            0.1,
            0,
        );
        let after = h.get(8, 8).expect("inside");
        assert!(after < 5000 && after > 1000, "spike {after}");
    }

    #[test]
    fn flatten_moves_towards_the_stroke_start() {
        let mut field = flat(16, 1000);
        field[0] = 9000;
        let mut h = Heights {
            side: 16,
            values: &mut field,
        };
        apply(
            &mut h,
            Brush {
                kind: BrushKind::Flatten,
                radius: 2.0,
                strength: 1.0,
            },
            (0.0, 0.0),
            0.1,
            1000,
        );
        assert_eq!(h.get(0, 0), Some(1000));
    }

    #[test]
    fn the_brush_is_bounded_by_the_map_edge() {
        let mut field = flat(8, 100);
        let mut h = Heights {
            side: 8,
            values: &mut field,
        };
        let changes = apply(
            &mut h,
            Brush {
                kind: BrushKind::Raise,
                radius: 6.0,
                strength: 1.0,
            },
            (0.0, 0.0),
            0.1,
            0,
        );
        assert!(!changes.is_empty());
        assert!(changes.iter().all(|c| c.x < 8 && c.y < 8));
    }
}

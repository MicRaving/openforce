// SPDX-License-Identifier: GPL-3.0-or-later
//! A progress bar's fill cut to the rounded trough it sits in (UI-01-T6b).
//!
//! The character window's level bar (`ui_cnt_charinfo_xpbar_bar`, 198 x 30) is a flat green
//! rectangle; the rounded ends belong to the frame (`ui_cnt_charinfo_xpbar_border`), whose
//! trough is the low-alpha pocket enclosed by the opaque rim. The fill is therefore drawn
//! through a mask made from that pocket, so at every fill level (and the full one) its left
//! cap, and its right cap when full, follow the trough instead of ending square.

use sf_render::hud::{Rect, Surface};

use crate::hud::Area;
use crate::paint::Paint;
use crate::skin::{AlphaMask, Skin};

/// Frame alpha at or above which a texel belongs to the rim, not to the trough.
pub const RIM_ALPHA: u8 = 200;

/// The trough of a frame: every texel connected to the centre of `(x, y, w, h)` (the bar's
/// rectangle in the frame's own pixels) whose alpha is below [`RIM_ALPHA`] is 255, the rest 0.
/// `alpha` is the frame's `fw x fh` alpha plane. `None` when the rectangle leaves the frame or
/// the centre sits on the rim.
pub fn trough_mask(
    alpha: &[u8],
    fw: u32,
    fh: u32,
    rect: (u32, u32, u32, u32),
) -> Option<AlphaMask> {
    let (x, y, w, h) = rect;
    if w == 0 || h == 0 || x.checked_add(w)? > fw || y.checked_add(h)? > fh {
        return None;
    }
    if alpha.len() != (fw as usize).checked_mul(fh as usize)? {
        return None;
    }
    let at = |cx: u32, cy: u32| alpha.get(cy as usize * fw as usize + cx as usize).copied();
    let open = |cx: u32, cy: u32| at(x + cx, y + cy).is_some_and(|a| a < RIM_ALPHA);
    let (sx, sy) = (w / 2, h / 2);
    if !open(sx, sy) {
        return None;
    }
    let mut out = vec![0u8; w as usize * h as usize];
    let mut stack = vec![(sx, sy)];
    while let Some((cx, cy)) = stack.pop() {
        let Some(cell) = out.get_mut(cy as usize * w as usize + cx as usize) else {
            continue;
        };
        if *cell != 0 || !open(cx, cy) {
            continue;
        }
        *cell = 255;
        if cx > 0 {
            stack.push((cx - 1, cy));
        }
        if cy > 0 {
            stack.push((cx, cy - 1));
        }
        if cx + 1 < w {
            stack.push((cx + 1, cy));
        }
        if cy + 1 < h {
            stack.push((cx, cy + 1));
        }
    }
    AlphaMask::from_alpha(w, h, out)
}

/// The trough of `frame` (drawn with its origin at the frame's own `(0, 0)`, `size` pixels)
/// at `rect`, read from the alpha the frame leaves on a clear surface.
pub fn trough_of_skin(
    frame: &Skin,
    size: (u32, u32),
    rect: (u32, u32, u32, u32),
) -> Option<AlphaMask> {
    let mut scratch = Surface::new(size.0, size.1).ok()?;
    frame.draw(&mut scratch, 0, 0);
    let mut alpha = Vec::with_capacity(size.0 as usize * size.1 as usize);
    for row in 0..size.1 {
        for col in 0..size.0 {
            alpha.push(scratch.pixel(col, row).map_or(0, |p| p[3]));
        }
    }
    trough_mask(&alpha, size.0, size.1, rect)
}

/// The columns of a `width`-wide bar that `done` of `span` fills: at least one while anything is
/// done, all of them once `done >= span`, none when nothing is done or the span is empty.
pub fn filled_columns(width: u32, done: u32, span: u32) -> u32 {
    if done == 0 || span == 0 || width == 0 {
        return 0;
    }
    let cols = u64::from(width) * u64::from(done.min(span)) / u64::from(span);
    u32::try_from(cols).unwrap_or(width).clamp(1, width)
}

/// Draw `fill` over the bar rectangle `area` (canvas pixels), `done / span` of it from the left,
/// through `trough`. The fill art keeps its own size (it is cut, not squeezed).
pub fn draw_fill(p: &mut Paint, trough: &AlphaMask, fill: &Skin, area: Area, done: u32, span: u32) {
    let cols = filled_columns(area.2, done, span);
    if cols == 0 {
        return;
    }
    let share = f64::from(cols) / f64::from(area.2.max(1));
    p.masked(trough, area, &|scratch: &mut Surface, w, h| {
        let cut = (f64::from(w) * share).round() as u32;
        fill_columns(scratch, fill, w, h, cut);
    });
}

/// Draw `fill` over a `w` x `h` scratch surface, keeping the first `cut` columns.
fn fill_columns(scratch: &mut Surface, fill: &Skin, w: u32, h: u32, cut: u32) {
    scratch.set_clip(Some(Rect::new(0, 0, cut.max(1), h)));
    fill.draw_into(
        scratch,
        0,
        0,
        i32::try_from(w).unwrap_or(0),
        i32::try_from(h).unwrap_or(0),
    );
}

/// [`draw_fill`] straight onto a surface: `rect` is the bar in surface pixels `(x, y, w, h)`.
pub fn draw_fill_on(
    surface: &mut Surface,
    trough: &AlphaMask,
    fill: &Skin,
    rect: (i32, i32, u32, u32),
    done: u32,
    span: u32,
) {
    let (x, y, w, h) = rect;
    let cut = filled_columns(w, done, span);
    if cut == 0 {
        return;
    }
    trough.paint(
        surface,
        (
            x,
            y,
            i32::try_from(w).unwrap_or(0),
            i32::try_from(h).unwrap_or(0),
        ),
        &|scratch| fill_columns(scratch, fill, w, h, cut),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 20 x 8 frame whose rim is a rounded pocket: rows 1..7, columns 1..19 minus the corners.
    fn frame() -> (Vec<u8>, u32, u32) {
        let (w, h) = (20u32, 8u32);
        let mut a = vec![255u8; (w * h) as usize];
        for y in 1..7u32 {
            for x in 1..19u32 {
                let corner = (y == 1 || y == 6) && (x == 1 || x == 18);
                if !corner {
                    a[(y * w + x) as usize] = 40;
                }
            }
        }
        (a, w, h)
    }

    #[test]
    fn the_mask_is_the_pocket_and_leaves_the_rounded_corners_out() {
        let (a, w, h) = frame();
        let m = trough_mask(&a, w, h, (0, 0, w, h)).unwrap();
        // Inside the pocket the whole rectangle is covered; at the corners it is not.
        assert_eq!(m.coverage(10, 4, w, h), 255);
        assert_eq!(m.coverage(1, 3, w, h), 255);
        assert_eq!(
            m.coverage(1, 1, w, h),
            0,
            "top-left corner is outside the trough"
        );
        assert_eq!(
            m.coverage(18, 6, w, h),
            0,
            "bottom-right corner is outside the trough"
        );
        assert_eq!(m.coverage(0, 3, w, h), 0, "the rim is outside");
    }

    #[test]
    fn a_pocket_not_connected_to_the_centre_stays_out() {
        let (mut a, w, h) = frame();
        // A wall splits the pocket at column 9..11; the far half is not part of the bar's trough.
        for y in 0..h {
            a[(y * w + 9) as usize] = 255;
        }
        let m = trough_mask(&a, w, h, (0, 0, w, h)).unwrap();
        // Centre is column 10 (right of the wall): the left half is not reached.
        assert_eq!(m.coverage(10, 3, w, h), 255);
        assert_eq!(m.coverage(4, 3, w, h), 0);
    }

    #[test]
    fn a_rect_off_the_frame_or_on_the_rim_gives_no_mask() {
        let (a, w, h) = frame();
        assert!(trough_mask(&a, w, h, (10, 0, 20, 8)).is_none());
        assert!(trough_mask(&a, w, h, (0, 0, 1, 1)).is_none());
        assert!(trough_mask(&a, w, 7, (0, 0, w, 7)).is_none());
    }

    #[test]
    fn filled_columns_at_each_level() {
        assert_eq!(filled_columns(198, 0, 35), 0);
        assert_eq!(filled_columns(198, 1, 35), 5);
        assert_eq!(
            filled_columns(198, 1, 1000),
            1,
            "a sliver still shows one column"
        );
        assert_eq!(filled_columns(198, 17, 35), 96);
        assert_eq!(filled_columns(198, 35, 35), 198);
        assert_eq!(filled_columns(198, 99, 35), 198, "overshoot is full");
        assert_eq!(filled_columns(198, 5, 0), 0);
    }

    /// The clip at every fill level on a painted surface: the covered columns are exactly the
    /// filled ones inside the pocket, and the rounded corners stay clear even when full.
    #[test]
    fn the_fill_is_clipped_to_the_trough_at_every_level() {
        let (a, w, h) = frame();
        let mask = trough_mask(&a, w, h, (0, 0, w, h)).unwrap();
        for (done, span) in [(0u32, 10u32), (1, 10), (5, 10), (10, 10)] {
            let cols = filled_columns(w, done, span);
            let mut s = Surface::new(w, h).unwrap();
            let cut = cols;
            // The same compositing as `draw_fill`: solid fill under a column clip, through the mask.
            mask.paint(&mut s, (0, 0, w as i32, h as i32), &|scratch| {
                scratch.set_clip(Some(Rect::new(0, 0, cut.max(1), h)));
                if cols > 0 {
                    scratch.fill_rect(Rect::new(0, 0, w, h), [0, 200, 0, 255]);
                }
            });
            for y in 0..h {
                for x in 0..w {
                    let lit = s.pixel(x, y).is_some_and(|p| p[3] > 0);
                    let inside = mask.coverage(x, y, w, h) > 0;
                    assert_eq!(lit, inside && x < cols, "done {done}: pixel ({x}, {y})");
                }
            }
        }
    }
}

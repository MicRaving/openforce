// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the bottom panel's two windows are: measured from the frame art itself.
//!
//! The panel art (`ui_bgr_bottom_selection`) draws each window of the detail view and of the
//! minimap as a flat, translucent black fill inside a gold border; the original shows its content
//! in exactly that fill. [`window_rect`] finds the fill by flood-filling from a seed point inside
//! it, so an element placed in the window can be fitted to the frame's inner rectangle instead of
//! to hand-set offsets, at any surface size (the art is stretched by the same scale as the
//! element). The HUD's window constants ([`crate::hud::DETAIL_WINDOW`], [`crate::hud::MINIMAP_MAP`])
//! hold the values this measures at the 1024 x 768 canvas, and `tests/hud_frames.rs` re-measures
//! them from the art at 1280x720, 1920x1080 and 2560x1440 so they cannot drift again.

use sf_render::hud::Surface;

/// The alpha range of the window fill (the art stores 136, with 124..=144 at its seams and
/// anti-aliased edges).
const FILL_ALPHA: std::ops::RangeInclusive<u8> = 100..=160;
/// The largest red/green/blue value of the fill (it is black).
const FILL_MAX_RGB: u8 = 6;

/// Whether a pixel belongs to a window fill.
fn is_fill(p: [u8; 4]) -> bool {
    FILL_ALPHA.contains(&p[3])
        && p[0] <= FILL_MAX_RGB
        && p[1] <= FILL_MAX_RGB
        && p[2] <= FILL_MAX_RGB
}

/// The bounding box `(x, y, w, h)` of the window fill connected to `seed`, in pixels of `art`
/// (the panel background drawn alone on a cleared surface). `None` when the seed is not on a
/// fill, or when the region is not a rectangle (it fills under 98 % of its box): a frame whose
/// window is not the plain rectangle this rule needs.
pub fn window_rect(art: &Surface, seed: (u32, u32)) -> Option<(u32, u32, u32, u32)> {
    let (w, h) = (art.width(), art.height());
    if !art.pixel(seed.0, seed.1).is_some_and(is_fill) {
        return None;
    }
    let mut seen = vec![false; (w as usize).checked_mul(h as usize)?];
    let mut stack = vec![seed];
    let (mut x0, mut y0, mut x1, mut y1) = (seed.0, seed.1, seed.0, seed.1);
    let mut count = 0u64;
    while let Some((x, y)) = stack.pop() {
        let Some(flag) = seen.get_mut(y as usize * w as usize + x as usize) else {
            continue;
        };
        if *flag || !art.pixel(x, y).is_some_and(is_fill) {
            continue;
        }
        *flag = true;
        count += 1;
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        if x > 0 {
            stack.push((x - 1, y));
        }
        if y > 0 {
            stack.push((x, y - 1));
        }
        if x + 1 < w {
            stack.push((x + 1, y));
        }
        if y + 1 < h {
            stack.push((x, y + 1));
        }
    }
    let (bw, bh) = (x1 - x0 + 1, y1 - y0 + 1);
    (count * 100 >= u64::from(bw) * u64::from(bh) * 98).then_some((x0, y0, bw, bh))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use sf_render::hud::Rect;

    /// A 40 x 30 surface: the translucent fill in `inner`, opaque gold everywhere else.
    fn framed(inner: Rect) -> Surface {
        let mut s = Surface::new(40, 30).unwrap();
        s.fill_rect(inner, [0, 0, 0, 136]);
        let gold = [200, 180, 100, 255];
        let (x, y, w, h) = (inner.x, inner.y, inner.w, inner.h);
        s.fill_rect(Rect::new(0, 0, 40, y.max(0) as u32), gold);
        s.fill_rect(
            Rect::new(0, y + h as i32, 40, 30 - (y + h as i32) as u32),
            gold,
        );
        s.fill_rect(Rect::new(0, y, x.max(0) as u32, h), gold);
        s.fill_rect(
            Rect::new(x + w as i32, y, 40 - (x + w as i32) as u32, h),
            gold,
        );
        s
    }

    #[test]
    fn the_window_is_the_fill_inside_the_border() {
        let s = framed(Rect::new(5, 4, 20, 18));
        assert_eq!(window_rect(&s, (10, 10)), Some((5, 4, 20, 18)));
    }

    #[test]
    fn a_seed_on_the_border_finds_nothing() {
        let s = framed(Rect::new(5, 4, 20, 18));
        assert_eq!(window_rect(&s, (1, 1)), None);
    }

    #[test]
    fn a_region_that_is_not_a_rectangle_is_refused() {
        let mut s = framed(Rect::new(5, 4, 20, 18));
        // A gold block bites a corner out of the fill.
        s.fill_rect(Rect::new(15, 4, 10, 10), [200, 180, 100, 255]);
        assert_eq!(window_rect(&s, (8, 18)), None);
    }
}

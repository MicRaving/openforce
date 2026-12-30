// SPDX-License-Identifier: GPL-3.0-or-later
//! Marks over the world: the selection circle, the hover marker, the health bar over a figure,
//! the damage numbers of a fight and the selection rectangle (`docs/spec/UI-01.md` UI-01-40,
//! `docs/spec/INPUT-01.md` INPUT-01-12).
//!
//! The original draws the circle and the bar as small meshes (`effect_mouseover.msh`,
//! `effect_mouseover_healthbar.msh`, built by 0x008876C0) placed at the figure. Here they are
//! drawn on the CPU into a window-sized overlay from the same projected positions: the circle is a
//! ring of ground points (so it follows the slope), the bar a rectangle above the head. The
//! overlay is premultiplied RGBA like the HUD frame and goes *under* it
//! ([`Overlay::under`]). Everything here is a pure function of the marks it is given, so a
//! capture is reproducible.
//!
//! The overlay has no depth buffer, so the ring is hidden where a figure stands in front of it:
//! a ring point behind a figure's feet and inside its screen silhouette is dropped
//! ([`Occluder`]). The damage numbers are set in the game's own font face (`sf_render::hud`),
//! a chest's hover mark is the same ring, green or red.

#![allow(clippy::indexing_slicing)]

use crate::gpu::Frame;
use crate::hud::{FontAtlas, Surface};
use crate::math::{smoothstep, Vec3};
use crate::scene::{band_fraction, BODY_BANDS};
use crate::std_camera::{HeightGrid, View};

/// How far a ring is lifted above the ground under it, world units (no z-fight: the overlay is
/// composited, not depth-tested).
const RING_LIFT: f32 = 0.05;

/// A premultiplied RGBA overlay the size of the window.
pub struct Overlay {
    width: u32,
    height: u32,
    rgba8: Vec<u8>,
    /// The boxes the frame's drawing primitives filled, one per primitive call; the layer and
    /// the pool take them joined where they touch ([`merged_dirty`]). Every plotted pixel lies in one of
    /// them (`plot` is private; the primitives are the only way in), so they are both the
    /// window's upload list and the next overlay's clear list.
    dirty: Vec<(u32, u32, u32, u32)>,
}

/// The most boxes a layer's upload list holds before they merge into their union (the
/// touched box): the HUD layer's own changes list caps at 64 the same way.
const DIRTY_CAP: usize = 64;

/// The last overlay's picture, kept for the next one of the same size (ours, perf4-r40): a
/// window-sized overlay is made every frame, and a fresh 8 MiB buffer is page-faulted in as it
/// is drawn and unmapped when it goes, which a fight's frame paid twice per frame (here and for
/// the layer's copy). Only the boxes the last overlay touched are cleared, so the new one starts
/// transparent exactly as a zeroed buffer does (perf2-r45: the boxes, not the whole touched
/// box - the marks of a fight spread over most of the window, and the clear is a memset of
/// every pixel they cover).
struct Spare {
    width: u32,
    height: u32,
    rgba8: Vec<u8>,
    /// The boxes to clear: the last layer's upload list (what the previous frame drew).
    dirty: Vec<(u32, u32, u32, u32)>,
}

thread_local! {
    /// The pool the overlay's buffer cycles through: taken by [`Overlay::new`], handed to the
    /// window inside the layer (perf2-r45's zero-copy `into_layer`), and returned by
    /// [`recycle_layer`] once the window has copied the pixels into its staging upload.
    static SPARE_RGBA: std::cell::RefCell<Vec<Spare>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// `x / 255` exactly, for every `x < 65536` (every product of two `u8`s), without
/// the division: the per-pixel blends below run this three to seven times a pixel
/// (cpuframe-r46). `((x + 1) * 257) >> 16` is the exact quotient for all 65536
/// inputs (the shift-and-add form `(x + 1 + (x >> 8)) >> 8` is one short at 65535,
/// which `div_255_matches_every_u8_product` caught).
fn div_255(x: u32) -> u32 {
    debug_assert!(x < 0x10000);
    ((x + 1) * 257) >> 16
}

impl Overlay {
    /// A transparent overlay.
    pub fn new(width: u32, height: u32) -> Self {
        let (width, height) = (width.max(1), height.max(1));
        // Take a same-size buffer from the pool (the window returns the last layer's, with the
        // boxes it drew); the taken boxes are cleared, so the buffer starts transparent
        // exactly as a fresh zeroed one does.
        let rgba8 = SPARE_RGBA.with(|s| {
            let mut pool = s.borrow_mut();
            let at = pool
                .iter()
                .position(|s| s.width == width && s.height == height);
            match at {
                Some(i) => {
                    let spare = &mut pool[i];
                    let mut rgba8 = std::mem::take(&mut spare.rgba8);
                    let cleared = std::mem::take(&mut spare.dirty);
                    pool.remove(i);
                    if rgba8.len() != width as usize * height as usize * 4 {
                        return vec![0; width as usize * height as usize * 4];
                    }
                    let row = width as usize * 4;
                    for &(x0, y0, x1, y1) in &cleared {
                        for y in y0..y1.min(height) {
                            let start = y as usize * row + x0 as usize * 4;
                            let end = y as usize * row + x1.min(width) as usize * 4;
                            if let Some(span) = rgba8.get_mut(start..end) {
                                span.fill(0);
                            }
                        }
                    }
                    rgba8
                }
                None => {
                    // A buffer of another size (a resize's leftover) is of no use here.
                    pool.clear();
                    vec![0; (width as usize) * (height as usize) * 4]
                }
            }
        });
        Self {
            width,
            height,
            rgba8,
            dirty: Vec::new(),
        }
    }

    /// Record a drawing primitive's box: every pixel the primitive plots lies in it, so the
    /// window's upload and the next overlay's clear can work box-wise instead of pixel-wise.
    fn touch_box(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        let (x0, y0) = (x0.max(0) as u32, y0.max(0) as u32);
        let (x1, y1) = (
            (x1.max(0) as u32).min(self.width),
            (y1.max(0) as u32).min(self.height),
        );
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        self.dirty.push((x0, y0, x1, y1));
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Lay `colour` with `alpha` (0..=255, straight) over one pixel; outside is dropped.
    /// Private: every caller is a primitive that has pushed its box, so the pixel is inside
    /// the frame's dirty list (the invariant the upload and the clear rest on).
    fn plot(&mut self, x: i32, y: i32, colour: [u8; 3], alpha: u8) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 || alpha == 0 {
            return;
        }
        let at = (y as usize * self.width as usize + x as usize) * 4;
        let a = u32::from(alpha);
        let inv = 255 - a;
        for (c, src) in colour.iter().enumerate() {
            let premul = div_255(u32::from(*src) * a);
            let dst = u32::from(self.rgba8[at + c]);
            self.rgba8[at + c] = (premul + div_255(dst * inv)).min(255) as u8;
        }
        let dst = u32::from(self.rgba8[at + 3]);
        self.rgba8[at + 3] = (a + div_255(dst * inv)).min(255) as u8;
    }

    /// The pixel at `(x, y)` as premultiplied RGBA.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let at = (y as usize * self.width as usize + x as usize) * 4;
        Some([
            self.rgba8[at],
            self.rgba8[at + 1],
            self.rgba8[at + 2],
            self.rgba8[at + 3],
        ])
    }

    /// Fill a rectangle (pixels, clipped).
    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, colour: [u8; 3], alpha: u8) {
        self.touch_box(x, y, x.saturating_add(w), y.saturating_add(h));
        if alpha == 0 {
            return;
        }
        let a = u32::from(alpha);
        let premul = [
            div_255(u32::from(colour[0]) * a),
            div_255(u32::from(colour[1]) * a),
            div_255(u32::from(colour[2]) * a),
        ];
        let inv = 255 - a;
        for yy in y..y.saturating_add(h) {
            self.blend_span(yy, x, x.saturating_add(w) - 1, premul, a, inv);
        }
    }

    /// A health bar at `(x0, y0)` of `size` pixels, its first `filled` columns in `life`: three
    /// layers, the dark frame (the bar grown one pixel, alpha 200), the grey trough (alpha 180)
    /// and the life part (opaque). An opaque pixel is the fill's colour whatever lay under it, so
    /// the frame and the trough are laid only where the life part does not cover them (perf-r68:
    /// the same pixels as the three stacked fills, `health_bar_equals_the_three_layers`; their
    /// blends under a full bar were two thirds of the bars' cost at 4K).
    /// `live` fades all of it (0x008881F0 multiplies the backdrop's and the fill's alpha).
    fn health_bar(
        &mut self,
        (x0, y0): (i32, i32),
        (full, hh): (i32, i32),
        filled: i32,
        life: [u8; 3],
        live: f32,
    ) {
        let filled = filled.clamp(0, full.max(0));
        let dark = [10, 10, 10];
        let (frame, trough) = (faded(200, live), faded(180, live));
        self.fill_rect(x0 - 1, y0 - 1, full + 2, 1, dark, frame);
        self.fill_rect(x0 - 1, y0 + hh, full + 2, 1, dark, frame);
        self.fill_rect(x0 - 1, y0, 1, hh, dark, frame);
        self.fill_rect(x0 + filled, y0, full + 1 - filled, hh, dark, frame);
        self.fill_rect(x0 + filled, y0, full - filled, hh, [48, 48, 48], trough);
        self.fill_rect(x0, y0, filled, hh, life, faded(255, live));
    }

    /// Blends one colour at one alpha over a horizontal span, clipped to the surface.
    /// The per-pixel arithmetic is [`Self::plot`]'s, with the bounds check and the blend
    /// factors hoisted out of the span (perf2-r45; the pixels are the same).
    fn blend_span(&mut self, y: i32, x0: i32, x1: i32, premul: [u32; 3], a: u32, inv: u32) {
        if y < 0 || y >= self.height as i32 || a == 0 {
            return;
        }
        let x0 = x0.max(0);
        let x1 = x1.min(self.width as i32 - 1);
        if x0 > x1 {
            return;
        }
        let row = y as usize * self.width as usize * 4;
        let lo = row + x0 as usize * 4;
        let hi = row + (x1 as usize + 1) * 4;
        let Some(span) = self.rgba8.get_mut(lo..hi) else {
            return;
        };
        if inv == 0 {
            // Opaque: the blend below gives `premul` and 255 whatever the pixel held
            // (`div_255(x * 0) = 0`), so the span is written straight (perf-r68; same bytes).
            let px = [premul[0] as u8, premul[1] as u8, premul[2] as u8, 255];
            for dst in span.as_chunks_mut::<4>().0 {
                *dst = px;
            }
            return;
        }
        for px in span.as_chunks_mut::<4>().0 {
            for c in 0..3 {
                px[c] = (premul[c] + div_255(u32::from(px[c]) * inv)).min(255) as u8;
            }
            px[3] = (a + div_255(u32::from(px[3]) * inv)).min(255) as u8;
        }
    }

    /// A filled convex quad (the placement heat map's one footprint cell): a scanline fill of the
    /// four projected corners.
    pub fn fill_quad(&mut self, p: [(f32, f32); 4], colour: [u8; 3], alpha: u8) {
        // A corner the projection could not place has no area: no edge through it is real.
        if !p.iter().all(|(x, y)| x.is_finite() && y.is_finite()) {
            return;
        }
        let y0 = p.iter().map(|(_, y)| *y).fold(f32::INFINITY, f32::min);
        let y1 = p.iter().map(|(_, y)| *y).fold(f32::NEG_INFINITY, f32::max);
        // Only the overlay's own rows can be filled: a corner close to the eye plane projects
        // millions of pixels out (`View::project` accepts any depth > 1e-4), and walking that
        // whole range did the edge maths per row while `fill_rect` clipped every row away
        // (audit 2026-12-12: a frozen frame). `line`'s `visible_steps` is the same clamp for a
        // segment. The cast saturates, so an unrepresentable corner clamps like a huge one.
        let (y0, y1) = (y0.ceil() as i32, y1.floor() as i32);
        let (y0, y1) = (y0.max(0), y1.min(self.height as i32 - 1));
        for y in y0..=y1 {
            let row = y as f32 + 0.5;
            let mut left = f32::INFINITY;
            let mut right = f32::NEG_INFINITY;
            for i in 0..4 {
                let (ax, ay) = p[i];
                let (bx, by) = p[(i + 1) % 4];
                if (ay <= row && by >= row) || (by <= row && ay >= row) {
                    let t = if (by - ay).abs() < 1e-6 {
                        0.0
                    } else {
                        (row - ay) / (by - ay)
                    };
                    let x = ax + (bx - ax) * t;
                    left = left.min(x);
                    right = right.max(x);
                }
            }
            if left.is_finite() && right.is_finite() && right > left {
                let (x0, w) = (left.round() as i32, (right - left).round().max(1.0) as i32);
                self.fill_rect(x0, y, w, 1, colour, alpha);
            }
        }
    }

    /// A line of `thick` pixels between two points.
    pub fn line(&mut self, a: (f32, f32), b: (f32, f32), thick: f32, colour: [u8; 3], alpha: u8) {
        let length = (b.0 - a.0).hypot(b.1 - a.1);
        let steps = length.ceil().max(1.0) as i32;
        let r = (thick * 0.5).max(0.5);
        self.touch_box(
            (a.0.min(b.0) - r).floor() as i32,
            (a.1.min(b.1) - r).floor() as i32,
            (a.0.max(b.0) + r).ceil() as i32 + 1,
            (a.1.max(b.1) + r).ceil() as i32 + 1,
        );
        if alpha == 0 {
            return;
        }
        // The pen is the same disc at every step: its rows once, not per step (perf2-r45).
        // A row's pixels are contiguous (|dx| <= sqrt(r*r + 0.5 - dy*dy)), the same set the
        // per-pixel test kept; the blend arithmetic per pixel is unchanged.
        let rr = r * r + 0.5;
        let lo = (-r).floor() as i32;
        let hi = r.ceil() as i32;
        let rows: Vec<(i32, i32)> = (lo..=hi)
            .filter_map(|dy| {
                let rest = rr - (dy * dy) as f32;
                (rest >= 0.0).then(|| (dy, rest.sqrt() as i32))
            })
            .collect();
        let strength = u32::from(alpha);
        let premul = [
            div_255(u32::from(colour[0]) * strength),
            div_255(u32::from(colour[1]) * strength),
            div_255(u32::from(colour[2]) * strength),
        ];
        let inv = 255 - strength;
        // Only the steps whose pen disc reaches the window can change a pixel: the others are
        // skipped, the visible ones sit at the same positions as in the full stepping (so the
        // picture is the same). A segment with an end millions of pixels out used to step once
        // per pixel of its whole length (O2-5: a 1.9 s frame).
        let Some((first, last)) = self.visible_steps(a, b, steps, r + 1.0) else {
            return;
        };
        if inv != 0 && self.counted_line(a, b, steps, (first, last), &rows, premul, strength, inv) {
            return;
        }
        for i in first..=last {
            let t = i as f32 / steps as f32;
            let (cx, cy) = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
            let ix = cx.round() as i32;
            let iy = cy.round() as i32;
            for (dy, dxmax) in &rows {
                self.blend_span(iy + dy, ix - dxmax, ix + dxmax, premul, strength, inv);
            }
        }
    }

    /// The line's blends of the stepping above, counted instead of replayed: every step lays the
    /// same colour at the same alpha, so a pixel's result depends only on how many pen discs
    /// cover it (the blend is one function applied that many times, in any order), and the
    /// function reaches a fixed point after a few applications (the alpha is high, so the
    /// pixel's old colour is a few percent per blend). The counts come from one difference
    /// array per row over the line's box; each covered pixel is blended until it stops changing
    /// or its count is spent. The bytes are those of the replay (`the_clipped_line_draws_the_
    /// pixels_of_the_unclipped_stepping`); a ring's 250 steps of a 9-row pen at 4K were 34,000
    /// blends. `false`: the box is too big for the scratch (a long line), the caller replays.
    #[allow(clippy::too_many_arguments)]
    fn counted_line(
        &mut self,
        a: (f32, f32),
        b: (f32, f32),
        steps: i32,
        (first, last): (i32, i32),
        rows: &[(i32, i32)],
        premul: [u32; 3],
        strength: u32,
        inv: u32,
    ) -> bool {
        const MAX_BOX: usize = 1 << 18;
        let centre = |i: i32| {
            let t = i as f32 / steps as f32;
            (
                (a.0 + (b.0 - a.0) * t).round() as i32,
                (a.1 + (b.1 - a.1) * t).round() as i32,
            )
        };
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
        for i in first..=last {
            let (ix, iy) = centre(i);
            min_x = min_x.min(ix);
            max_x = max_x.max(ix);
            min_y = min_y.min(iy);
            max_y = max_y.max(iy);
        }
        let reach_x = rows.iter().map(|r| r.1).max().unwrap_or(0);
        let lo = rows.iter().map(|r| r.0).min().unwrap_or(0);
        let hi = rows.iter().map(|r| r.0).max().unwrap_or(0);
        let bx0 = min_x.saturating_sub(reach_x).max(0);
        let bx1 = max_x.saturating_add(reach_x).min(self.width as i32 - 1);
        let by0 = min_y.saturating_add(lo).max(0);
        let by1 = max_y.saturating_add(hi).min(self.height as i32 - 1);
        if bx0 > bx1 || by0 > by1 {
            return true;
        }
        let (bw, bh) = ((bx1 - bx0 + 2) as usize, (by1 - by0 + 1) as usize);
        if bw * bh > MAX_BOX {
            return false;
        }
        thread_local! {
            static COUNTS: std::cell::RefCell<Vec<u16>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        COUNTS.with(|counts| {
            let mut counts = counts.borrow_mut();
            // The scan below leaves every cell it passes at zero, so the scratch only grows.
            if counts.len() < bw * bh {
                counts.resize(bw * bh, 0);
            }
            for i in first..=last {
                let (ix, iy) = centre(i);
                for (dy, dxmax) in rows {
                    let y = iy + dy;
                    if y < by0 || y > by1 {
                        continue;
                    }
                    let (xs, xe) = ((ix - dxmax).max(bx0), (ix + dxmax).min(bx1));
                    if xs > xe {
                        continue;
                    }
                    let row = (y - by0) as usize * bw;
                    if let Some(c) = counts.get_mut(row + (xs - bx0) as usize) {
                        *c = c.wrapping_add(1);
                    }
                    if let Some(c) = counts.get_mut(row + (xe + 1 - bx0) as usize) {
                        *c = c.wrapping_sub(1);
                    }
                }
            }
            for y in by0..=by1 {
                let row = (y - by0) as usize * bw;
                let pixels = (y as usize * self.width as usize + bx0 as usize) * 4;
                let mut run = 0u16;
                for x in 0..bw {
                    let Some(cell) = counts.get_mut(row + x) else {
                        break;
                    };
                    run = run.wrapping_add(*cell);
                    *cell = 0;
                    if run == 0 || x + 1 == bw {
                        continue;
                    }
                    let at = pixels + x * 4;
                    let Some(px) = self.rgba8.get_mut(at..at + 4) else {
                        continue;
                    };
                    for _ in 0..run {
                        let mut next = [0u8; 4];
                        for c in 0..3 {
                            next[c] = (premul[c] + div_255(u32::from(px[c]) * inv)).min(255) as u8;
                        }
                        next[3] = (strength + div_255(u32::from(px[3]) * inv)).min(255) as u8;
                        if next == [px[0], px[1], px[2], px[3]] {
                            break;
                        }
                        px.copy_from_slice(&next);
                    }
                }
            }
        });
        true
    }

    /// The range of step indices `0..=steps` of the segment `a`-`b` whose pen centre lies within
    /// `reach` pixels of the window (Liang-Barsky against the window grown by `reach`, widened by
    /// two steps for rounding); `None` when no step does or a coordinate is not finite.
    fn visible_steps(
        &self,
        a: (f32, f32),
        b: (f32, f32),
        steps: i32,
        reach: f32,
    ) -> Option<(i32, i32)> {
        if ![a.0, a.1, b.0, b.1].iter().all(|v| v.is_finite()) {
            return None;
        }
        let (x0, y0) = (f64::from(a.0), f64::from(a.1));
        let (dx, dy) = (f64::from(b.0) - x0, f64::from(b.1) - y0);
        let reach = f64::from(reach) + 1.0;
        let (mut t0, mut t1) = (0.0f64, 1.0f64);
        for (p, q) in [
            (-dx, x0 + reach),
            (dx, f64::from(self.width) + reach - x0),
            (-dy, y0 + reach),
            (dy, f64::from(self.height) + reach - y0),
        ] {
            if p == 0.0 {
                if q < 0.0 {
                    return None;
                }
            } else {
                let t = q / p;
                if p < 0.0 {
                    t0 = t0.max(t);
                } else {
                    t1 = t1.min(t);
                }
            }
        }
        if t0 > t1 {
            return None;
        }
        let steps_f = f64::from(steps);
        let first = ((t0 * steps_f).floor() as i32 - 2).max(0);
        let last = ((t1 * steps_f).ceil() as i32 + 2).min(steps);
        (first <= last).then_some((first, last))
    }

    /// One line of a game font face with its left edge at `left` and its middle at `y` (the
    /// developer menu's text; the same shadowed ink as the damage numbers).
    pub fn text_left(&mut self, face: &FontAtlas, text: &str, left: i32, y: i32, colour: [u8; 3]) {
        let width = i32::try_from(face.text_width(text)).unwrap_or(0);
        draw_face_text(
            self,
            face,
            text,
            (left + width / 2) as f32,
            y as f32,
            colour,
            255,
        );
    }

    /// Lay this overlay under a HUD frame of the same size (the frame is premultiplied: colour
    /// plus what shows through).
    pub fn under(&self, hud: &mut Frame) {
        if hud.width != self.width || hud.height != self.height {
            return;
        }
        for (px, mark) in hud
            .rgba8
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(self.rgba8.as_chunks::<4>().0.iter())
        {
            let inv = 255 - u32::from(px[3]);
            if inv == 0 {
                continue;
            }
            for c in 0..4 {
                px[c] = (u32::from(px[c]) + div_255(u32::from(mark[c]) * inv)).min(255) as u8;
            }
        }
    }

    /// Lay this overlay over an opaque picture of the same size (a capture's 3D backdrop).
    pub fn over(&self, picture: &mut Frame) {
        if picture.width != self.width || picture.height != self.height {
            return;
        }
        for (px, mark) in picture
            .rgba8
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(self.rgba8.as_chunks::<4>().0.iter())
        {
            let inv = 255 - u32::from(mark[3]);
            for c in 0..3 {
                px[c] = (u32::from(mark[c]) + div_255(u32::from(px[c]) * inv)).min(255) as u8;
            }
        }
    }

    /// The layer for the window: the whole overlay, moved zero-copy (perf2-r45), with the one
    /// box to upload — what the previous frame cleared (so the texture loses it again) unioned
    /// with what this frame drew. `None` when nothing was drawn: the window draws nothing and
    /// keeps its texture.
    pub fn into_layer(mut self) -> Option<crate::ui_window::MarksLayer> {
        let (width, height) = (self.width, self.height);
        if self.dirty.is_empty() {
            return None;
        }
        let upload = union_box(self.dirty.iter().copied())
            .unwrap_or_else(|| crate::hud::Rect::new(0, 0, width, height));
        let dirty = merged_dirty(&self.dirty);
        let frame = crate::gpu::Frame {
            width,
            height,
            rgba8: std::mem::take(&mut self.rgba8),
        };
        drop(self); // the buffer is taken; the drop's check skips the pool, the rest frees
        Some(crate::ui_window::MarksLayer {
            width,
            height,
            frame: std::sync::Arc::new(frame),
            drawn: upload,
            dirty,
            shared: false,
        })
    }

    /// The frame (premultiplied RGBA) as the presenter takes it.
    pub fn into_frame(mut self) -> Frame {
        Frame {
            width: self.width,
            height: self.height,
            rgba8: std::mem::take(&mut self.rgba8),
        }
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        let rgba8 = std::mem::take(&mut self.rgba8);
        if rgba8.len() != self.width as usize * self.height as usize * 4 {
            return; // the buffer moved into a layer; the window recycles it
        }
        // Only a buffer whose drawing is fully described by its dirty list may be reused:
        // the next overlay clears exactly those boxes. (A buffer drawn some other way —
        // there is no such caller, `plot` is private to the primitives — is freed instead.)
        if self.dirty.is_empty() {
            return;
        }
        // What this frame drew is what the next overlay must clear (`merged_dirty`).
        let dirty = merged_dirty(&self.dirty);
        let spare = Spare {
            width: self.width,
            height: self.height,
            rgba8,
            dirty,
        };
        // A thread being torn down has no pool left; the buffer is simply freed.
        let _ = SPARE_RGBA.try_with(|s| {
            let mut pool = s.borrow_mut();
            // The pool holds a couple of window-sized buffers (the marks and the developer
            // menu's overlay alternate inside one frame); anything more is freed.
            if pool.len() < 4 {
                pool.push(spare);
            }
        });
    }
}

/// Hand a layer's pixels and its clear list back for the next [`Overlay::new`] (the window
/// drops the frame's marks layer once it has copied the pixels into its staging upload).
/// A layer without a clear list is refused: its buffer's pixels are not described, so the
/// next overlay could not clear them (a reused buffer must start transparent).
pub(crate) fn recycle_layer(
    width: u32,
    height: u32,
    rgba8: Vec<u8>,
    dirty: Vec<(u32, u32, u32, u32)>,
) {
    if dirty.is_empty() {
        return;
    }
    let _ = SPARE_RGBA.try_with(|s| {
        let mut pool = s.borrow_mut();
        if pool.len() < 4 {
            pool.push(Spare {
                width,
                height,
                rgba8,
                dirty,
            });
        }
    });
}

/// A frame's primitive boxes as the clear and upload list: the boxes that overlap or touch are
/// joined into their bounding box until none does (every input box lies inside one output box,
/// so the list still covers every plotted pixel); only when more than [`DIRTY_CAP`] boxes stay
/// apart do they collapse into their union (perf-r68). A 4K fight's ~120 primitive boxes
/// (bars, rings, numbers) merge into 9-23 boxes of ~0.8 M pixels, where their union was 4.5-7.6 M
/// of the 8.3 M - the next overlay's memset and the window's copy were that union.
fn merged_dirty(boxes: &[(u32, u32, u32, u32)]) -> Vec<(u32, u32, u32, u32)> {
    let mut out: Vec<(u32, u32, u32, u32)> = Vec::with_capacity(boxes.len().min(DIRTY_CAP));
    for &b in boxes {
        if b.0 >= b.2 || b.1 >= b.3 {
            continue;
        }
        let mut b = b;
        while let Some(i) = out
            .iter()
            .position(|o| b.0 <= o.2 && o.0 <= b.2 && b.1 <= o.3 && o.1 <= b.3)
        {
            let o = out.swap_remove(i);
            b = (b.0.min(o.0), b.1.min(o.1), b.2.max(o.2), b.3.max(o.3));
        }
        out.push(b);
    }
    if out.len() > DIRTY_CAP {
        return union_box(out.iter().copied())
            .map(|r| {
                (
                    r.x.max(0) as u32,
                    r.y.max(0) as u32,
                    (r.x.max(0) as u32).saturating_add(r.w),
                    (r.y.max(0) as u32).saturating_add(r.h),
                )
            })
            .into_iter()
            .collect();
    }
    out
}

/// The one box covering all of `boxes` (the upload list is a single `write_texture`: many
/// small ones cost more in per-call driver work than one bigger memcpy saves).
fn union_box(boxes: impl Iterator<Item = (u32, u32, u32, u32)>) -> Option<crate::hud::Rect> {
    boxes
        .filter(|b| b.0 < b.2 && b.1 < b.3)
        .fold(
            None,
            |acc: Option<(u32, u32, u32, u32)>, (x0, y0, x1, y1)| {
                Some(match acc {
                    None => (x0, y0, x1, y1),
                    Some((ax0, ay0, ax1, ay1)) => {
                        (ax0.min(x0), ay0.min(y0), ax1.max(x1), ay1.max(y1))
                    }
                })
            },
        )
        .map(|(x0, y0, x1, y1)| crate::hud::Rect::new(x0 as i32, y0 as i32, x1 - x0, y1 - y0))
}

/// One key of a ring's colour curve: the colour and the time it starts at, seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TintKey {
    pub rgba: [u8; 4],
    pub at: f32,
}

/// The colour a keyed curve shows at `t`: linear between the two keys around `t`, the first key
/// before the first time and the last key after the last one (the engine's clamp; a curve with one
/// key is constant). `0x00886F10`: `*argument 1 != 0` is the single-colour branch, else the keys at
/// `+0x14` (stride 0x18: RGBA at +0, the time at +0x10, the reciprocal of the interval at +0x14,
/// the count at +0x1c, the loop bit at +0x18). Empty is transparent black.
pub fn sample_tint(keys: &[TintKey], t: f32) -> [u8; 4] {
    let Some(first) = keys.first() else {
        return [0, 0, 0, 0];
    };
    if t <= first.at || keys.len() == 1 {
        return first.rgba;
    }
    for pair in keys.windows(2) {
        let [a, b] = pair else { continue };
        if t < b.at {
            let span = b.at - a.at;
            let f = if span > 0.0 { (t - a.at) / span } else { 1.0 };
            let mix = |i: usize| {
                let (x, y) = (f32::from(a.rgba[i]), f32::from(b.rgba[i]));
                (x + (y - x) * f).round().clamp(0.0, 255.0) as u8
            };
            return [mix(0), mix(1), mix(2), mix(3)];
        }
    }
    keys.last().map_or(first.rgba, |k| k.rgba)
}

/// Whose side a marked thing is on: the colour of its circle.
///
/// The engine's rule is **one colour curve per picked category** (UI-01-294): the
/// mouse-over object keeps thirteen curves at `+0x5C + category * 0x30`, and the constructor
/// `0x008858A0` fills every one with constant key colours (alpha 179/255). `0x009A1D80` names a
/// category per picked entity and the ring draw samples its curve at t = 0 (`0x00888EA0`);
/// categories 0 and 12 are not drawn. Each variant below is one of those categories, so a figure,
/// a building and a monument of one relation need not share a colour. The categories 2, 6, 8 and
/// 10 are three-key pulses (0.4 s a loop) that no picked entity takes through `0x009A1D80`; the
/// highlight list (`0x00888790`) samples them at its entry's age, and what feeds it is unread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Category 3: the player's own figure.
    Own,
    /// Category 1: the player's own building or monument.
    OwnBuilding,
    /// Category 7: another owner's figure or building that is hostile.
    Hostile,
    /// Category 5: a monument whose owner is hostile.
    HostileMonument,
    /// Category 11: another owner's figure or building that is not hostile, and every map object
    /// that is not a monument (a deposit, a portal, a prop, a gravestone).
    Object,
    /// Category 9: a monument that is unowned or whose owner is not hostile.
    Monument,
    /// Ours: the DropPoint cells (display only).
    Neutral,
    /// Category 2: the green pulse - a cursor behaviour whose constructor word `+0x1C` is 1, and
    /// the loot behaviour over a chest it may open now (0x00A3A9C0, UI-01-331).
    PulseGreen,
    /// Category 6: the red pulse - a behaviour of constructor word 3 (attack).
    PulseRed,
    /// Category 8: the yellow pulse - a behaviour of constructor word 4.
    PulseYellow,
    /// Category 10: the blue pulse - a behaviour of constructor word 2 (talk, gather, portal walk,
    /// rally point; the base slot 0x00A3A900).
    PulseBlue,
}

/// The loop of the pulsing categories, seconds: the constructor `0x008858A0` writes the curve's
/// rate as 0.4 over its length, so the three keys at 0, 0.5 and 1 run once per 0.4 s (UI-01-294).
pub const PULSE_PERIOD: f32 = 0.4;

impl Side {
    /// The colour curve's keys for this category, ascending in time: one key each (see [`Side`]),
    /// or the pulses' three keys at 0, 0.5 and 1 of their loop.
    pub fn keys(self) -> &'static [TintKey] {
        macro_rules! one {
            ($r:expr, $g:expr, $b:expr) => {
                &[TintKey {
                    rgba: [$r, $g, $b, 179],
                    at: 0.0,
                }]
            };
        }
        macro_rules! pulse {
            ([$r0:expr, $g0:expr, $b0:expr], [$r1:expr, $g1:expr, $b1:expr]) => {
                &[
                    TintKey {
                        rgba: [$r0, $g0, $b0, 179],
                        at: 0.0,
                    },
                    TintKey {
                        rgba: [$r1, $g1, $b1, 179],
                        at: 0.5,
                    },
                    TintKey {
                        rgba: [$r0, $g0, $b0, 179],
                        at: 1.0,
                    },
                ]
            };
        }
        match self {
            Side::Own => one!(30, 255, 29),
            Side::OwnBuilding => one!(32, 198, 32),
            Side::Hostile => one!(255, 43, 43),
            Side::HostileMonument => one!(196, 33, 33),
            Side::Object => one!(40, 131, 255),
            Side::Monument => one!(33, 103, 198),
            Side::Neutral => one!(206, 190, 122),
            Side::PulseGreen => pulse!([11, 98, 10], [30, 255, 29]),
            Side::PulseRed => pulse!([98, 10, 10], [255, 43, 43]),
            Side::PulseYellow => pulse!([98, 95, 10], [255, 247, 40]),
            Side::PulseBlue => pulse!([10, 43, 98], [40, 131, 255]),
        }
    }

    /// Whether the category's curve loops (the four pulses).
    pub fn pulses(self) -> bool {
        matches!(
            self,
            Side::PulseGreen | Side::PulseRed | Side::PulseYellow | Side::PulseBlue
        )
    }

    /// The ring's colour and alpha at `t` seconds into its curve (0x00886F10): a one-key curve
    /// is constant, a pulse runs its keys once per [`PULSE_PERIOD`] and loops.
    pub fn rgba_at(self, t: f32) -> [u8; 4] {
        let at = if self.pulses() {
            (t / PULSE_PERIOD).rem_euclid(1.0)
        } else {
            t
        };
        sample_tint(self.keys(), at)
    }

    /// The ring's colour at `t` seconds into its curve ([`Side::rgba_at`]). The highlight list
    /// samples an entry at its age (0x00888790); ours samples the pulses at the frame's clock.
    pub fn colour_at(self, t: f32) -> [u8; 3] {
        let rgba = self.rgba_at(t);
        [rgba[0], rgba[1], rgba[2]]
    }

    /// The name the scenario probes report (`rts.hover_rings`): the relation, whatever the
    /// category of the thing (`Own`, `Hostile`, `Object`, `Neutral`). A pulse names the relation
    /// of its colour (green `Own`, red `Hostile`, blue `Object`, yellow `Neutral`).
    pub fn relation_name(self) -> &'static str {
        match self {
            Side::Own | Side::OwnBuilding | Side::PulseGreen => "Own",
            Side::Hostile | Side::HostileMonument | Side::PulseRed => "Hostile",
            Side::Object | Side::Monument | Side::PulseBlue => "Object",
            Side::Neutral | Side::PulseYellow => "Neutral",
        }
    }

    /// The colour of a filled ground cell (the placement heat map and the DropPoint cells,
    /// ours): the muted marks family, not the engine's ring curves.
    fn colour(self) -> [u8; 3] {
        match self {
            Side::Own | Side::OwnBuilding | Side::PulseGreen => [120, 196, 140],
            Side::Hostile | Side::HostileMonument | Side::PulseRed => [212, 112, 104],
            Side::Object | Side::Monument | Side::PulseBlue => [99, 198, 255],
            Side::Neutral | Side::PulseYellow => [206, 190, 122],
        }
    }
}
/// A ring on the ground.
#[derive(Clone, Copy, Debug)]
pub struct Circle {
    /// Game-space x, y of the centre (cells times the cell size).
    pub at: [f32; 2],
    /// Radius in world units.
    pub radius: f32,
    pub side: Side,
    /// True for the hover marker (thinner, fainter) and false for a selection.
    pub hover: bool,
}

/// A filled cell on the ground (the placement heat map: one footprint cell, green where the
/// building may cover it, red where it may not).
#[derive(Clone, Copy, Debug)]
pub struct CellMark {
    /// Game-space x, y of the cell's centre (cells times the cell size).
    pub at: [f32; 2],
    /// Half the cell's side in world units.
    pub half: f32,
    pub side: Side,
}

/// A health bar over a figure.
#[derive(Clone, Copy, Debug)]
pub struct Bar {
    /// Game-space x, y of the figure and the z of the top of its head.
    pub at: [f32; 3],
    /// Current life over maximum, `0.0..=1.0`.
    pub ratio: f32,
    pub side: Side,
    /// Why the bar is there: a figure the player selected or points at, or one in a fight. The
    /// `When hurt` level draws only the first kind, the `Always` level every figure.
    pub reason: BarReason,
    /// Half the bar's width in world units (a figure's is [`BAR_HALF_FIGURE`]; a building's bar
    /// spans its own footprint - worldfx-r47).
    pub half: f32,
    /// The figure or building it belongs to.
    pub entity: Option<Entity>,
    /// Whether the pointer alone brought it: it then fades with the ring ([`Highlights`]).
    pub hover: bool,
    /// The share of its full opacity it is drawn at (0x008881F0).
    pub live: f32,
}

/// Half the width of a figure's health bar, world units (the draw clamps it in pixels).
pub const BAR_HALF_FIGURE: f32 = 0.7;

/// Why a figure's health bar is asked for (ours, UI-01-43; the `HealthBars` row).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarReason {
    /// The figure is selected, or the pointer is over it.
    Selected,
    /// The figure swung, was swung at or was hurt a moment ago.
    Fight,
    /// The figure's life is below its maximum (the owner's `When hurt` level).
    Hurt,
}

/// When a figure's health bar is drawn (the `HealthBars` row of the options, ours; the original's
/// own rule is the `OnKey` level with Alt, `CUiMouseBehaviourHealthbarOnly` 0x00A3B220 and the
/// select tool's modifier test 0x00A3F050).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HealthBars {
    /// Every figure the marks carry.
    Always,
    /// The selected and the hovered figure, and a figure in a fight: today's rule, the default.
    #[default]
    WhenHurt,
    /// Nothing, unless the reveal key is held (the original's Alt).
    OnKey,
    /// Nothing.
    Never,
}

impl HealthBars {
    /// Whether the bar with this reason is drawn at this level, the reveal key held or not.
    pub fn shows(self, reason: BarReason, reveal_held: bool) -> bool {
        match self {
            HealthBars::Always => true,
            // The owner's rule: a figure's bar shows while its life is below its maximum, plus
            // the figures today's rule already showed (selected, hovered, in a fight).
            HealthBars::WhenHurt => {
                matches!(
                    reason,
                    BarReason::Selected | BarReason::Fight | BarReason::Hurt
                )
            }
            HealthBars::OnKey => reveal_held,
            HealthBars::Never => false,
        }
    }
}

/// Which bars of a mark list are drawn: the level, and whether the reveal key is held.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BarGate {
    pub level: HealthBars,
    pub reveal_held: bool,
}

impl BarGate {
    /// Whether this bar is drawn.
    pub fn shows(&self, bar: &Bar) -> bool {
        match self.level {
            // `When hurt` means what it says (owner, 2026-11-24): a figure at full life shows no
            // bar, selected, hovered or just swung at, and a bar appears with the first wound.
            HealthBars::WhenHurt => bar.ratio < 1.0,
            level => level.shows(bar.reason, self.reveal_held),
        }
    }
}

/// A damage number rising from a figure.
#[derive(Clone, Debug)]
pub struct Floater {
    pub at: [f32; 3],
    /// What it shows: a number, or `miss`.
    pub text: String,
    /// `0.0` (just born) to `1.0` (gone).
    pub age: f32,
    pub colour: [u8; 3],
    /// How far it has risen at the end of its life, world units.
    pub rise: f32,
    /// Whether it fades in the second half of its life; else it stands at full strength until
    /// it goes (a delivery's number, UI-01-360).
    pub fades: bool,
}

/// How far a damage number rises, world units (ours, UI-01-43).
pub const DAMAGE_RISE: f32 = 1.6;

/// The name over what the pointer marks (0x00888B50, UI-01-339): white over a black outline,
/// centred on the point and standing on it.
#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    /// What it names, so its fade goes on while the pointer rests on it: a kind and an id of the
    /// caller's choice.
    pub entity: Entity,
    /// Whether it fades: the names of the highlight list do (a figure, a building, a monument);
    /// a portal's and a deposit's are drawn apart, at once (0x00A3F050).
    pub fades: bool,
    /// The live value, `0.0..=1.0`: the ink is white times it.
    pub live: f32,
    /// The entity's place, at its model's top plus [`LABEL_LIFT`].
    pub at: [f32; 3],
    pub text: String,
}

/// How far over the model's top the name stands, world units (0x00888B50).
pub const LABEL_LIFT: f32 = 0.4;

/// The time constant the highlight list's live values run with, seconds (0x00888790).
const HIGHLIGHT_FADE_TIME: f32 = 0.05;

/// The live value a name is drawn above (0x00888B50).
const LABEL_SHOWN_ABOVE: f32 = 0.7;

/// The live value an entry leaves the list below: no picture shows it any more.
const HIGHLIGHT_GONE: f32 = 0.001;

/// What a mark belongs to: a kind and an id of the caller's choice.
pub type Entity = (u8, u32);

/// One entry of the highlight list: the marked entity, its live value and what it last showed.
#[derive(Clone, Debug)]
pub struct Highlight {
    pub entity: Entity,
    /// `0.0..=1.0`: the share of its full opacity the ring and the bar are drawn at.
    pub live: f32,
    pub ring: Option<SceneRing>,
    /// The bar the pointer alone brought; a figure whose bar shows anyway has none here.
    pub bar: Option<Bar>,
    pub label: Option<Label>,
}

/// The rings, bars and names coming and going under the pointer: the highlight list (0x00888790).
/// An entry's live value closes on 1 while the pointer marks its entity and on 0 after, by
/// `dt / (dt + 0.05)` of what is left (0x004DE5E0). The engine walks the list twice a frame, for
/// the rings and bars (0x00889070) and then for the names (0x008890C0), and both walks move it.
#[derive(Clone, Debug, Default)]
pub struct Highlights {
    entries: Vec<Highlight>,
}

impl Highlights {
    /// One frame of `dt` seconds: `marks` carries what the pointer marks now, each mark with its
    /// entity, and leaves with every ring, bar and name at its live value, those of the entries
    /// on their way out included. `refresh` puts such an entry where its entity stands now, or
    /// answers false when the entity is gone: the entry then goes at once.
    pub fn step(
        &mut self,
        marks: &mut Marks,
        dt: f32,
        mut refresh: impl FnMut(&mut Highlight) -> bool,
    ) {
        let dt = dt.max(0.0);
        let share = dt / (dt + HIGHLIGHT_FADE_TIME);
        let mut marked: Vec<Highlight> = Vec::new();
        {
            let mut entry = |entity: Entity| -> usize {
                let at = marked.iter().position(|e| e.entity == entity);
                at.unwrap_or_else(|| {
                    let live = self.live(entity).unwrap_or(0.0);
                    marked.push(Highlight {
                        entity,
                        live,
                        ring: None,
                        bar: None,
                        label: None,
                    });
                    marked.len() - 1
                })
            };
            let rings: Vec<_> = (marks.rings.iter().filter(|r| r.circle.hover))
                .filter_map(|r| Some((entry(r.entity?), *r)))
                .collect();
            let bars: Vec<_> = (marks.bars.iter().filter(|b| b.hover))
                .filter_map(|b| Some((entry(b.entity?), *b)))
                .collect();
            let labels: Vec<_> = (marks.labels.iter().filter(|l| l.fades))
                .map(|l| (entry(l.entity), l.clone()))
                .collect();
            for (i, ring) in rings {
                if let Some(e) = marked.get_mut(i) {
                    e.ring = Some(ring);
                }
            }
            for (i, bar) in bars {
                if let Some(e) = marked.get_mut(i) {
                    e.bar = Some(bar);
                }
            }
            for (i, label) in labels {
                if let Some(e) = marked.get_mut(i) {
                    e.label = Some(label);
                }
            }
        }
        // The marks the list draws leave the frame's own lists; the rest (a selection's ring, a
        // hurt figure's bar, a deposit's name) stays as it is.
        marks
            .rings
            .retain(|r| !r.circle.hover || r.entity.is_none());
        marks.bars.retain(|b| !b.hover || b.entity.is_none());
        marks.labels.retain(|l| !l.fades);
        let is_marked = |entity| marked.iter().any(|e: &Highlight| e.entity == entity);
        self.entries
            .retain_mut(|e| !is_marked(e.entity) && refresh(e));
        for e in &mut self.entries {
            e.live -= share * e.live;
        }
        for e in &mut marked {
            e.live += share * (1.0 - e.live);
        }
        // The first walk's rings and bars. An entity the selection rings (or that shows a bar
        // anyway) keeps that one mark.
        for e in self.entries.iter().chain(&marked) {
            if let Some(ring) = e.ring {
                if !marks.rings.iter().any(|r| r.entity == Some(e.entity)) {
                    marks.rings.push(SceneRing {
                        live: e.live,
                        ..ring
                    });
                }
            }
            if let Some(bar) = e.bar {
                if !marks.bars.iter().any(|b| b.entity == Some(e.entity)) {
                    marks.bars.push(Bar {
                        live: e.live,
                        ..bar
                    });
                }
            }
        }
        // The second walk moves the values again and draws the names.
        for e in &mut self.entries {
            e.live -= share * e.live;
        }
        for e in &mut marked {
            e.live += share * (1.0 - e.live);
        }
        self.entries.append(&mut marked);
        self.entries.retain(|e| e.live > HIGHLIGHT_GONE);
        let shown = self.entries.iter().filter(|e| e.live > LABEL_SHOWN_ABOVE);
        marks.labels.extend(shown.filter_map(|e| {
            e.label.clone().map(|label| Label {
                live: e.live,
                ..label
            })
        }));
    }

    /// The live value of an entity's entry.
    pub fn live(&self, entity: Entity) -> Option<f32> {
        let e = self.entries.iter().find(|e| e.entity == entity)?;
        Some(e.live)
    }

    /// Forget every entry (a cutscene, a pinned view).
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

impl Label {
    /// The box the name takes in a `w` x `h` window, its outline included; `None` where its point
    /// is behind the camera.
    pub fn rect(
        &self,
        view: &View,
        face: &FontAtlas,
        (w, h): (u32, u32),
    ) -> Option<crate::hud::Rect> {
        let at = view.project(Vec3::new(self.at[0], self.at[1], self.at[2]), w, h)?;
        let size = (
            i32::try_from(face.text_width(&self.text)).unwrap_or(0),
            i32::from(face.table().line_height()),
        );
        let (x, y) = label_corner(at, size, (w, h));
        let pad = label_pad(h);
        let side = |n: i32| u32::try_from(n + 2 * pad).unwrap_or(0);
        Some(crate::hud::Rect::new(
            x - pad,
            y - pad,
            side(size.0),
            side(size.1),
        ))
    }
}

/// How much wider than the face's own one pixel a name's outline is in a window `height` pixels
/// high, pixels. The shipped `_outline` sheets are one pixel wide at every size, so the names of a
/// 4K window were hard to read; ours keeps the width's share of the window from 1080 rows up
/// (owner 12-23, UI-01-339).
fn outline_extra(height: u32) -> f32 {
    (height as f32 / 1080.0 - 1.0).max(0.0)
}

/// Room for a name's outline round its ink, pixels.
fn label_pad(height: u32) -> i32 {
    2 + outline_extra(height).ceil() as i32
}

/// Where a label's box of `size` pixels goes in a window of `window` pixels when the point it
/// stands on is at `at`: centred over it, a fiftieth of the window's height from the left and the
/// right edge and a tenth from the top at least (0x00888B50).
fn label_corner(at: (f32, f32), size: (i32, i32), window: (u32, u32)) -> (i32, i32) {
    let (w, h) = (window.0 as i32, window.1 as i32);
    let (side, top) = (h / 50, h / 10);
    let x = (at.0 - size.0 as f32 * 0.5).floor() as i32;
    let y = (at.1 - size.1 as f32).floor() as i32;
    (x.min(w - side - size.0).max(side), y.max(top))
}

/// A figure that can hide what is behind it: its feet, its height and the half-width of its
/// silhouette at each band up from the feet (game space, world units). The bands come from the
/// drawn mesh ([`crate::scene::solid_of_mesh`] / [`crate::scene::solid_of_node`]), so the
/// occluder is the body's own picture and not a rectangle a head-height wide.
#[derive(Clone, Copy, Debug)]
pub struct Occluder {
    /// The feet: x, y and the ground height there (the bottom of the body).
    pub at: [f32; 3],
    /// From the feet to the top of the head.
    pub height: f32,
    /// Half the width of the body at each of [`BODY_BANDS`] heights, feet first.
    pub profile: [f32; BODY_BANDS],
}

impl Occluder {
    /// A body as wide as `radius` from its feet to its top: a chest, a building's footprint.
    pub fn column(at: [f32; 3], height: f32, radius: f32) -> Self {
        Self {
            at,
            height,
            profile: [radius.max(0.02); BODY_BANDS],
        }
    }

    /// A body measured in silhouette bands, at the feet's place.
    pub fn from_solid(solid: &crate::scene::Solid, at: [f32; 3]) -> Self {
        Self {
            at,
            height: solid.height,
            profile: solid.profile,
        }
    }
}

/// A chest's hover mark: the same ground ring as a figure's, around `at`, green when the hero
/// can open the chest now and red otherwise (the muted colours of [`Side::Own`] and
/// [`Side::Hostile`]). The chest itself hides the part of the ring behind it, as a figure does.
#[derive(Clone, Copy, Debug)]
pub struct ChestMark {
    /// Game-space x, y of the chest.
    pub at: [f32; 2],
    /// Half the side of the chest's footprint, world units; the ring is sized from it.
    pub half: f32,
    /// From the ground to the top of the chest, world units.
    pub height: f32,
    pub open: bool,
}

impl ChestMark {
    /// The ring around the chest: clear of its corners.
    fn ring(&self) -> Circle {
        Circle {
            at: self.at,
            radius: self.half * 1.6,
            side: if self.open { Side::Own } else { Side::Hostile },
            hover: true,
        }
    }
}

/// A selection or hover ring of the mouse-over effect (a figure's, a building's, a map
/// object's, a chest's): drawn by the scene as the engine's torus ([`Marks::scene_rings`],
/// UI-01-299), not into the overlay.
#[derive(Clone, Copy, Debug)]
pub struct SceneRing {
    /// What it rings; a hover ring with an entity fades in and out ([`Highlights`]).
    pub entity: Option<Entity>,
    /// The share of its category's alpha it is drawn at (0x00887F30).
    pub live: f32,
    pub circle: Circle,
    /// The entity's own ground height: the torus is level at it, centred on [`Circle::at`].
    pub ground: f32,
    /// How far above the ground the torus stands (`effects::ring::RING_LIFT`; a building's is
    /// `BUILDING_RING_LIFT`).
    pub lift: f32,
}

/// Everything to mark in one frame.
#[derive(Clone, Debug, Default)]
pub struct Marks {
    /// The mouse-over effect's rings (selected, hovered, in the dragged rectangle; figures,
    /// buildings, map objects, chests, a lootable corpse): the scene's tori.
    pub rings: Vec<SceneRing>,
    /// The rings the overlay draws, draped on the ground: the DropPoint cells (ours).
    pub circles: Vec<Circle>,
    /// The placement heat map's filled footprint cells (drawn under the rings).
    pub cells: Vec<CellMark>,
    pub bars: Vec<Bar>,
    pub floaters: Vec<Floater>,
    /// The names over what the pointer marks (and marked a moment ago).
    pub labels: Vec<Label>,
    /// The figures that hide the ring points behind them.
    pub occluders: Vec<Occluder>,
    pub chests: Vec<ChestMark>,
    /// The queued orders of the selected figures (flags and dotted walks, RTS-01-38).
    pub trails: Vec<crate::trails::Trail>,
    /// The selection rectangle being dragged, in window pixels (two opposite corners).
    pub rect: Option<((f32, f32), (f32, f32))>,
    /// Which of the bars are drawn: the `HealthBars` level and the reveal key (ours, UI-01-43).
    pub gate: BarGate,
    /// The clock the pulsing ring categories are sampled at, seconds (ringpulse, UI-01-294: the
    /// highlight list samples an entry at its age, 0x00888790; ours at the frame's game time).
    pub pulse_time: f32,
}

/// One band of a body projected to the window: its rows (screen y, top-down) and the half-width
/// of the body's picture there, pixels.
#[derive(Clone, Copy, Debug)]
struct ScreenBand {
    top: f32,
    bottom: f32,
    half: f32,
}

/// An occluder projected to the window: where the body's axis shows (x), the top of its head,
/// its depth at the feet, and one row span per silhouette band.
#[derive(Clone, Copy, Debug)]
struct ScreenOccluder {
    x: f32,
    top: f32,
    feet_y: f32,
    depth: f32,
    bands: [ScreenBand; BODY_BANDS],
}

/// How far past the body's picture a ring point is still dropped, window pixels: a pixel of
/// slack for the ring's own thickness, no more.
const OCCLUDER_SLACK: f32 = 1.0;

fn screen_occluder(o: &Occluder, view: &View, w: u32, h: u32) -> Option<ScreenOccluder> {
    if !o.height.is_finite() || o.height <= 0.0 {
        return None;
    }
    let feet = Vec3::new(o.at[0], o.at[1], o.at[2]);
    let up = Vec3::new(0.0, 0.0, 1.0);
    let (fx, fy) = view.project(feet, w, h)?;
    let mut bands = [ScreenBand {
        top: 0.0,
        bottom: 0.0,
        half: 0.0,
    }; BODY_BANDS];
    let mut top = fy;
    for (i, band) in bands.iter_mut().enumerate() {
        let h0 = o.height * band_fraction(i);
        let h1 = o.height * band_fraction(i + 1);
        let y0 = view.project(feet + up.scale(h1), w, h)?.1;
        let y1 = view.project(feet + up.scale(h0), w, h)?.1;
        // The band's picture is as wide as the band's own half-width at its own depth: project
        // a point that far along the camera's right and measure the pixel distance.
        let mid = feet + up.scale((h0 + h1) * 0.5);
        let (ax, _) = view.project(mid, w, h)?;
        let (sx, _) = view.project(mid + view.right.scale(o.profile[i]), w, h)?;
        *band = ScreenBand {
            top: y0.min(y1),
            bottom: y0.max(y1),
            half: (sx - ax).abs(),
        };
        top = top.min(band.top);
    }
    Some(ScreenOccluder {
        x: fx,
        top,
        feet_y: fy,
        depth: (feet - view.eye).dot(view.forward),
        bands,
    })
}

/// A ring's vertex: its 3-D place, its depth along the view, and where it shows.
type RingVertex = (Vec3, f32, Option<(f32, f32)>);

/// Where the segment from `front` (depth `d_front` >= `near`) to `back` (depth `d_back` < `near`)
/// crosses the near plane, projected to the window.
#[allow(clippy::too_many_arguments)]
fn near_cut(
    front: Vec3,
    d_front: f32,
    back: Vec3,
    d_back: f32,
    near: f32,
    view: &View,
    w: u32,
    h: u32,
) -> Option<(f32, f32)> {
    let span = d_front - d_back;
    if span <= 0.0 {
        return None;
    }
    let t = (d_front - near) / span;
    let cut = front + (back - front).scale(t);
    view.project(cut, w, h)
}

/// Whether a ground point (at `depth`, shown at `at`) is behind a body that stands in front of
/// it: deeper than the body's feet and inside the part of its picture at that row.
fn hidden_by(depth: f32, at: (f32, f32), occluders: &[ScreenOccluder]) -> bool {
    occluders.iter().any(|o| {
        depth > o.depth + 0.05
            && at.1 >= o.top - OCCLUDER_SLACK
            && at.1 <= o.feet_y + OCCLUDER_SLACK
            && o.bands.iter().any(|b| {
                at.1 >= b.top - OCCLUDER_SLACK
                    && at.1 <= b.bottom + OCCLUDER_SLACK
                    && (at.0 - o.x).abs() <= b.half + OCCLUDER_SLACK
            })
    })
}

/// An alpha at a live value.
fn faded(alpha: u8, live: f32) -> u8 {
    (f32::from(alpha) * live.clamp(0.0, 1.0)).round() as u8
}

impl Marks {
    /// The mouse-over rings as the scene draws them, in the category's colour and alpha.
    pub fn scene_rings(&self) -> Vec<crate::effects::GroundRing> {
        self.rings
            .iter()
            .map(|f| {
                let [r, g, b, a] = f.circle.side.rgba_at(self.pulse_time);
                crate::effects::GroundRing {
                    at: [f.circle.at[0], f.circle.at[1], f.ground],
                    radius: f.circle.radius,
                    rgba: [r, g, b, faded(a, f.live)],
                    lift: f.lift,
                }
            })
            .collect()
    }

    /// Whether the overlay has nothing to draw (the mouse-over rings are the scene's).
    pub fn is_empty(&self) -> bool {
        self.circles.is_empty()
            && self.cells.is_empty()
            && !self.bars.iter().any(|b| self.gate.shows(b))
            && self.floaters.is_empty()
            && self.labels.is_empty()
            && self.chests.is_empty()
            && self.trails.is_empty()
            && self.rect.is_none()
    }

    /// Draw every mark into `out`, projected through `view`; the ground under a circle comes from
    /// `heights`, and the damage numbers are set in `face` (none: they are not drawn).
    pub fn draw(
        &self,
        view: &View,
        heights: &HeightGrid,
        out: &mut Overlay,
        face: Option<&FontAtlas>,
    ) {
        self.draw_timed(view, heights, out, face, None);
    }

    /// [Marks::draw], returning what each phase cost (the slow-frame line and the cost tests
    /// read it).
    pub fn draw_timed(
        &self,
        view: &View,
        heights: &HeightGrid,
        out: &mut Overlay,
        face: Option<&FontAtlas>,
        label_face: Option<&FontAtlas>,
    ) -> DrawTimes {
        let (w, h) = (out.width(), out.height());
        let near = crate::std_camera::near().max(1e-3);
        let t_start = std::time::Instant::now();
        let scale = (h as f32 / 540.0).max(1.0);
        let chest_bodies = self.chests.iter().map(|m| {
            Occluder::column(
                [m.at[0], m.at[1], heights.world_height(m.at[0], m.at[1])],
                m.height,
                m.half,
            )
        });
        // The occluders are only read to hide a ring point behind a body. Without a ring (no
        // selection, no hover, no chest) nothing reads them, so a fight with no selection pays
        // for none (ours, perf3-r40: the owner's 256-caster stress test has no selection, and
        // projecting 256 bodies was most of this overlay's CPU). With a ring, a body can still
        // only cover one of its pixels when the body's picture and the ring's picture overlap
        // on the screen and the body stands in front of the ring point. Both pictures' screen
        // x-ranges come from one projection each (the body's feet, the ring's centre) and the
        // projection's scale `w / (2 tan(fov/2))`; the test is generous (the ring's terrain
        // lift and the pixel rounding live in the slack), so an occluder it drops could never
        // cover a ring point (framerate-r45; the unit test holds both directions).
        let focal = w as f32 / (2.0 * (crate::std_camera::horizontal_fov(w, h) * 0.5).tan());
        let ring_boxes: Vec<(f32, f32, f32, f32)> = self
            .circles
            .iter()
            .filter_map(|c| {
                let centre = Vec3::new(
                    c.at[0],
                    c.at[1],
                    heights.world_height(c.at[0], c.at[1]) + RING_LIFT,
                );
                let (cx, _) = view.project(centre, w, h)?;
                let depth = (centre - view.eye).dot(view.forward);
                let r_px = c.radius * focal / depth;
                Some((cx, r_px, depth, c.radius))
            })
            .chain(self.chests.iter().filter_map(|m| {
                let centre = Vec3::new(
                    m.at[0],
                    m.at[1],
                    heights.world_height(m.at[0], m.at[1]) + RING_LIFT,
                );
                let (cx, _) = view.project(centre, w, h)?;
                let depth = (centre - view.eye).dot(view.forward);
                let radius = m.half * 1.6;
                Some((cx, radius * focal / depth, depth, radius))
            }))
            .collect();
        let over_a_ring = |o: &Occluder| {
            let width = o.profile.iter().cloned().fold(0.0f32, f32::max);
            let feet = Vec3::new(o.at[0], o.at[1], o.at[2]);
            let Some((sx, _)) = view.project(feet, w, h) else {
                return false;
            };
            let depth = (feet - view.eye).dot(view.forward);
            // The body's widest screen reach: its greatest profile width is at some band, and
            // a band can sit closer to the eye than the feet are (a tall body seen from
            // above) — scale by the shallowest depth the body can reach, `feet - height`,
            // so the bound stays generous.
            let near = (depth - o.height).max(0.1);
            let half_px = width * focal / near;
            ring_boxes.iter().any(|(cx, r_px, ring_depth, radius)| {
                // In front of the ring's farthest point (a ring point deeper than the body
                // cannot be hidden by it), and the two pictures' screen x-ranges overlap.
                depth + 0.05 < ring_depth + radius + 2.5
                    && (sx - cx).abs() <= r_px + half_px + 2.0 + OCCLUDER_SLACK
            })
        };
        let screen: Vec<ScreenOccluder> = if self.circles.is_empty() && self.chests.is_empty() {
            Vec::new()
        } else {
            self.occluders
                .iter()
                .filter(|o| over_a_ring(o))
                .copied()
                .chain(chest_bodies)
                .filter_map(|o| screen_occluder(&o, view, w, h))
                .collect()
        }; // The placement heat map's cells first, under the rings: a translucent filled quad per
           // footprint cell, its corners on the ground.
        let t_screen = t_start.elapsed().as_secs_f64() * 1000.0;
        for cell in &self.cells {
            let mut corners = [(0.0f32, 0.0f32); 4];
            let mut ok = true;
            for (i, (sx, sy)) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
                .iter()
                .enumerate()
            {
                let x = cell.at[0] + sx * cell.half;
                let y = cell.at[1] + sy * cell.half;
                let p = Vec3::new(x, y, heights.world_height(x, y) + RING_LIFT);
                match view.project(p, w, h) {
                    Some(at) => corners[i] = at,
                    None => ok = false,
                }
            }
            if ok {
                out.fill_quad(corners, cell.side.colour(), 96);
            }
        }
        let t_cells = t_start.elapsed().as_secs_f64() * 1000.0;
        crate::trails::draw(&self.trails, view, heights, out, face);
        let t_trails = t_start.elapsed().as_secs_f64() * 1000.0;
        let rings = self
            .circles
            .iter()
            .copied()
            .chain(self.chests.iter().map(ChestMark::ring));
        for c in rings {
            const SEGMENTS: usize = 40;
            // Each vertex: its 3-D place, its depth along the view, and where it shows (`None`
            // when it is closer than the near plane or a body in front of it hides it).
            // Each vertex first, then the bodies that can reach the ring's picture at all: a
            // body hides a point only inside its own screen box, so the bodies whose box misses
            // the box of the ring's projected points are not asked per vertex (the test per
            // vertex is the same, over fewer bodies: the picture is unchanged).
            let raw: Vec<RingVertex> = (0..=SEGMENTS)
                .map(|i| {
                    let a = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
                    let (x, y) = (c.at[0] + a.cos() * c.radius, c.at[1] + a.sin() * c.radius);
                    let p = Vec3::new(x, y, heights.world_height(x, y) + RING_LIFT);
                    let depth = (p - view.eye).dot(view.forward);
                    let at = if depth >= near {
                        view.project(p, w, h)
                    } else {
                        None
                    };
                    (p, depth, at)
                })
                .collect();
            let (mut lo, mut hi) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
            for (_, _, at) in &raw {
                if let Some((x, y)) = *at {
                    lo = (lo.0.min(x), lo.1.min(y));
                    hi = (hi.0.max(x), hi.1.max(y));
                }
            }
            let near_bodies: Vec<ScreenOccluder> = screen
                .iter()
                .filter(|o| {
                    let reach = o.bands.iter().fold(0.0f32, |m, b| m.max(b.half)) + OCCLUDER_SLACK;
                    o.x + reach >= lo.0
                        && o.x - reach <= hi.0
                        && o.feet_y + OCCLUDER_SLACK >= lo.1
                        && o.top - OCCLUDER_SLACK <= hi.1
                })
                .copied()
                .collect();
            let ring: Vec<RingVertex> = raw
                .into_iter()
                .map(|(p, depth, at)| {
                    let at = at.filter(|at| !hidden_by(depth, *at, &near_bodies));
                    (p, depth, at)
                })
                .collect();
            let (thick, alpha) = if c.hover {
                (1.2 * scale, 150)
            } else {
                (1.8 * scale, 235)
            };
            // The colour is the category's curve: a one-key category is the same at any time
            // (the ring loop samples at 0, 0x00888EA0); a pulse runs at the frame's clock
            // (ringpulse; the highlight list samples its entry's age, 0x00888790).
            let colour = c.side.colour_at(self.pulse_time);
            for pair in ring.windows(2) {
                let &[(pa, da, a), (pb, db, b)] = pair else {
                    continue;
                };
                match (a, b) {
                    (Some(a), Some(b)) => out.line(a, b, thick, colour, alpha),
                    // One end is in front of the near plane and shows, the other is closer than
                    // the plane (or behind the eye, where a projection is meaningless): the
                    // segment is cut at the plane in 3-D and the cut point is projected.
                    (Some(a), None) if db < near => {
                        if let Some(cut) = near_cut(pa, da, pb, db, near, view, w, h) {
                            out.line(a, cut, thick, colour, alpha);
                        }
                    }
                    (None, Some(b)) if da < near => {
                        if let Some(cut) = near_cut(pb, db, pa, da, near, view, w, h) {
                            out.line(cut, b, thick, colour, alpha);
                        }
                    }
                    _ => {}
                }
            }
        }
        let t_rings = t_start.elapsed().as_secs_f64() * 1000.0;
        for b in &self.bars {
            // The `HealthBars` level decides (ours, UI-01-43): the gate is the only place a bar
            // is dropped, so a level's effect is exactly this loop.
            if !self.gate.shows(b) {
                continue;
            }
            // A bar closer than the near plane is not in the picture (its projection runs off
            // to millions of pixels as the depth goes to zero).
            if (Vec3::new(b.at[0], b.at[1], b.at[2]) - view.eye).dot(view.forward) < near {
                continue;
            }
            let left = view.project(Vec3::new(b.at[0], b.at[1], b.at[2]), w, h);
            let Some((cx, cy)) = left else { continue };
            // The bar is a fixed width in the world, so it shrinks with distance (the original
            // clamps the factor to 0.33..2; here to a readable range in pixels).
            let side = Vec3::new(
                b.at[0] + view.right.x * b.half,
                b.at[1] + view.right.y * b.half,
                b.at[2] + view.right.z * b.half,
            );
            let half = view
                .project(side, w, h)
                .map_or(20.0, |(sx, _)| (sx - cx).abs());
            let half = half.clamp(12.0 * scale * 0.5, 60.0 * scale);
            let height = (half * 0.2).clamp(3.0, 12.0 * scale);
            let (x0, y0) = (
                (cx - half).round() as i32,
                (cy - height - 2.0).round() as i32,
            );
            let full = (half * 2.0).round() as i32;
            let hh = height.round() as i32;
            let filled = ((b.ratio.clamp(0.0, 1.0)) * full as f32).round() as i32;
            let life = life_colour(b.ratio);
            out.health_bar((x0, y0), (full, hh), filled, life, b.live);
        }
        let t_bars = t_start.elapsed().as_secs_f64() * 1000.0;
        if let Some(face) = face {
            for f in &self.floaters {
                let age = f.age.clamp(0.0, 1.0);
                let p = Vec3::new(f.at[0], f.at[1], f.at[2] + age * f.rise);
                let Some((x, y)) = view.project(p, w, h) else {
                    continue;
                };
                // Muted and gently faded: full strength for the first half of its life, then a
                // smooth fade to nothing.
                let alpha = if f.fades {
                    ((1.0 - smoothstep(0.5, 1.0, age)) * FLOATER_ALPHA) as u8
                } else {
                    u8::MAX
                };
                draw_face_text(out, face, &f.text, x, y, f.colour, alpha);
            }
        }
        if let Some(face) = label_face.or(face) {
            for label in &self.labels {
                if let Some(r) = label.rect(view, face, (w, h)) {
                    draw_label(out, face, &label.text, (r.x, r.y), label.live);
                }
            }
        }
        if let Some((a, b)) = self.rect {
            let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
            let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
            out.fill_rect(
                x0 as i32,
                y0 as i32,
                (x1 - x0) as i32,
                (y1 - y0) as i32,
                [120, 230, 140],
                36,
            );
            let t = scale;
            for (p, q) in [
                ((x0, y0), (x1, y0)),
                ((x1, y0), (x1, y1)),
                ((x1, y1), (x0, y1)),
                ((x0, y1), (x0, y0)),
            ] {
                out.line(p, q, t, [150, 255, 170], 230);
            }
        }
        DrawTimes {
            occluders: t_screen,
            cells: t_cells - t_screen,
            trails: t_trails - t_cells,
            rings: t_rings - t_trails,
            bars: t_bars - t_rings,
            rest: t_start.elapsed().as_secs_f64() * 1000.0 - t_bars,
        }
    }
}

/// What the phases of one [Marks::draw_timed] cost, milliseconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct DrawTimes {
    pub occluders: f64,
    pub cells: f64,
    pub trails: f64,
    pub rings: f64,
    pub bars: f64,
    pub rest: f64,
}

impl DrawTimes {
    pub fn total(&self) -> f64 {
        self.occluders + self.cells + self.trails + self.rings + self.bars + self.rest
    }
}

/// The colour of the filled part of a bar: a muted green when full, through a muted amber to a
/// muted red (draft: the original indexes a colour spline by `100.5 - ratio * 100`, 0x008881F0;
/// the keys are not read).
pub fn life_colour(ratio: f32) -> [u8; 3] {
    const FULL: [f32; 3] = [130.0, 192.0, 128.0];
    const MID: [f32; 3] = [206.0, 190.0, 122.0];
    const LOW: [f32; 3] = [212.0, 112.0, 104.0];
    let mix = |a: [f32; 3], b: [f32; 3], t: f32| -> [u8; 3] {
        let at = |i: usize| (a[i] + (b[i] - a[i]) * t).round().clamp(0.0, 255.0) as u8;
        [at(0), at(1), at(2)]
    };
    let r = ratio.clamp(0.0, 1.0);
    if r >= 0.5 {
        mix(MID, FULL, (r - 0.5) * 2.0)
    } else {
        mix(LOW, MID, r * 2.0)
    }
}

/// Draw one line of a game font face centred on `(x, y)`, with a dark one-pixel shadow. The face
/// is the HUD's own (the size of the window); the ink is taken from its coverage, by drawing the
/// line in white on a clear scratch surface and reading the red channel back.
pub(crate) fn draw_face_text(
    out: &mut Overlay,
    face: &FontAtlas,
    text: &str,
    x: f32,
    y: f32,
    colour: [u8; 3],
    alpha: u8,
) {
    const PAD: i32 = 2;
    let width = i32::try_from(face.text_width(text)).unwrap_or(0);
    let line = i32::from(face.table().line_height());
    let (sw, sh) = (
        u32::try_from(width + 2 * PAD).unwrap_or(0),
        u32::try_from(line + 2 * PAD).unwrap_or(0),
    );
    let left = (x - width as f32 * 0.5).round() as i32 - PAD;
    let top = (y - line as f32 * 0.5).round() as i32 - PAD;
    // The shadow sits one pixel down-right of the ink, so the box reaches one past both.
    out.touch_box(left, top, left + sw as i32 + 1, top + sh as i32 + 1);
    let Ok(mut scratch) = Surface::new(sw.max(1), sh.max(1)) else {
        return;
    };
    scratch.fill([0, 0, 0, 0]);
    face.draw_text(&mut scratch, PAD, PAD, text);
    let coverage = |sx: u32, sy: u32| scratch.pixel(sx, sy).map_or(0, |px| u32::from(px[0]));
    let strength = u32::from(alpha);
    // The shadow first, so that it never darkens the ink of the same line.
    for sy in 0..sh {
        for sx in 0..sw {
            let c = coverage(sx, sy);
            if c > 0 {
                let a = c * strength / 255 / 2;
                out.plot(
                    left + sx as i32 + 1,
                    top + sy as i32 + 1,
                    [0, 0, 0],
                    a as u8,
                );
            }
        }
    }
    for sy in 0..sh {
        for sx in 0..sw {
            let c = coverage(sx, sy);
            if c > 0 {
                let a = c * strength / 255;
                out.plot(left + sx as i32, top + sy as i32, colour, a as u8);
            }
        }
    }
}

/// A picture of coverages, `width` wide, with every covered pixel grown by `extra` pixels all
/// round: a pixel takes the strongest neighbour, whole within `extra` and running out over the
/// next pixel.
fn widened(cover: &[u8], width: usize, extra: f32) -> Vec<u8> {
    let reach = extra.ceil() as i32;
    let width = width.max(1);
    let near: Vec<(i32, i32, f32)> = (-reach..=reach)
        .flat_map(|y| (-reach..=reach).map(move |x| (x, y)))
        .map(|(x, y)| (x, y, (extra + 1.0 - (x as f32).hypot(y as f32)).min(1.0)))
        .filter(|(_, _, share)| *share > 0.0)
        .collect();
    let mut out = cover.to_vec();
    for (i, c) in cover.iter().enumerate().filter(|(_, c)| **c > 0) {
        let (x, y) = ((i % width) as i32, (i / width) as i32);
        for (dx, dy, share) in &near {
            let (Ok(nx), Ok(ny)) = (usize::try_from(x + dx), usize::try_from(y + dy)) else {
                continue;
            };
            if nx >= width {
                continue;
            }
            if let Some(o) = out.get_mut(ny * width + nx) {
                *o = (*o).max(faded(*c, *share));
            }
        }
    }
    out
}

/// A name in the box whose upper left is `(left, top)` ([`Label::rect`]): the face's `_outline`
/// sheet first, widened for a window above 1080 rows, then the ink, white times `live`
/// (0x00888B50; a face without the sheet draws the ink alone).
fn draw_label(out: &mut Overlay, face: &FontAtlas, text: &str, (left, top): (i32, i32), live: f32) {
    let (extra, pad) = (outline_extra(out.height()), label_pad(out.height()));
    let side = |n: i32| u32::try_from(n + 2 * pad).unwrap_or(1).max(1);
    let width = side(i32::try_from(face.text_width(text)).unwrap_or(0));
    let height = side(i32::from(face.table().line_height()));
    out.touch_box(left, top, left + width as i32, top + height as i32);
    let Ok(mut scratch) = Surface::new(width, height) else {
        return;
    };
    scratch.fill([0, 0, 0, 0]);
    let ink = (live.clamp(0.0, 1.0) * 255.0).round() as u8;
    if extra > 0.0 && face.has_outline() {
        face.draw_outline(&mut scratch, pad, pad, text);
        let at = |i: usize| (i as u32 % width, i as u32 / width);
        let cover: Vec<u8> = (0..width as usize * height as usize)
            .map(|i| scratch.pixel(at(i).0, at(i).1).map_or(0, |p| p[3]))
            .collect();
        scratch.fill([0, 0, 0, 0]);
        for (i, a) in widened(&cover, width as usize, extra)
            .into_iter()
            .enumerate()
        {
            scratch.blend(at(i).0, at(i).1, [0, 0, 0, a]);
        }
        face.draw_ink(&mut scratch, pad, pad, text, [ink; 3]);
    } else {
        face.draw_text_tinted(&mut scratch, pad, pad, text, [ink; 3]);
    }
    for y in 0..height {
        for x in 0..width {
            let Some([r, g, b, a]) = scratch.pixel(x, y) else {
                continue;
            };
            if a > 0 {
                // The surface is premultiplied; the overlay takes the plain colour.
                let plain = |c: u8| (u32::from(c) * 255 / u32::from(a)).min(255) as u8;
                out.plot(left + x as i32, top + y as i32, [r, g, b].map(plain), a);
            }
        }
    }
}

/// The strongest a damage number is drawn (muted: not fully opaque).
const FLOATER_ALPHA: f32 = 200.0;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::std_camera::StdCamera;
    use crate::ui_window::union_rect;

    fn name(entity: (u8, u32), fades: bool) -> Label {
        Label {
            entity,
            fades,
            live: 0.0,
            at: [0.0; 3],
            text: "Wolf".into(),
        }
    }

    fn hover_ring(entity: Entity, hover: bool) -> SceneRing {
        SceneRing {
            entity: Some(entity),
            live: 1.0,
            circle: Circle {
                at: [1.0, 2.0],
                radius: 0.5,
                side: Side::Own,
                hover,
            },
            ground: 0.0,
            lift: 0.1,
        }
    }

    /// 0x00888790, 0x004DE5E0, 0x00889070, 0x008890C0: the list moves twice a frame. (Until
    /// hover182 this test held one step a frame, which brought a name in the fifth frame.)
    #[test]
    fn a_name_fades_in_and_out_and_a_deposits_does_not() {
        const DT: f32 = 1.0 / 60.0;
        let mut fades = Highlights::default();
        let shown = |fades: &mut Highlights, on: Option<Label>| {
            let mut marks = Marks {
                labels: on.into_iter().collect(),
                ..Marks::default()
            };
            fades.step(&mut marks, DT, |_| true);
            marks.labels.first().map(|l| l.live)
        };
        let wolf = || Some(name((0, 7), true));
        // A quarter of the rest each step: 0.44 and 0.68 after two frames, then over 0.7.
        assert_eq!(shown(&mut fades, wolf()), None);
        assert_eq!(shown(&mut fades, wolf()), None);
        let first = shown(&mut fades, wolf()).unwrap();
        assert!((first - 0.8220).abs() < 0.001, "{first}");
        for _ in 0..30 {
            shown(&mut fades, wolf());
        }
        assert!(shown(&mut fades, wolf()).unwrap() > 0.99);
        assert_eq!(shown(&mut fades, None), None, "gone in the first frame");
        // A deposit's name is drawn apart, at once.
        fades.clear();
        assert_eq!(shown(&mut fades, Some(name((3, 1), false))), Some(0.0));
        assert_eq!(shown(&mut fades, None), None);
    }

    /// 0x00887F30, 0x008881F0: the ring's and the bar's opacity is the entry's live value after
    /// the frame's first step; what the selection draws does not fade (0x00888EA0).
    #[test]
    fn a_ring_and_a_bar_fade_with_their_entry() {
        const DT: f32 = 1.0 / 60.0;
        let wolf = (0, 7);
        let bar = Bar {
            at: [0.0; 3],
            ratio: 1.0,
            side: Side::Own,
            reason: BarReason::Selected,
            half: BAR_HALF_FIGURE,
            entity: Some(wolf),
            hover: true,
            live: 1.0,
        };
        let hovered = || Marks {
            rings: vec![hover_ring(wolf, true)],
            bars: vec![bar],
            ..Marks::default()
        };
        let mut list = Highlights::default();
        let mut frame = |mut marks: Marks| {
            list.step(&mut marks, DT, |_| true);
            let ring: Vec<f32> = marks.rings.iter().map(|r| r.live).collect();
            let bars: Vec<f32> = marks.bars.iter().map(|b| b.live).collect();
            (ring, bars)
        };
        for want in [0.25, 0.5781, 0.7627, 0.8665] {
            let (ring, bars) = frame(hovered());
            assert!((ring[0] - want).abs() < 0.001, "{ring:?} for {want}");
            assert_eq!(ring, bars);
        }
        for _ in 0..30 {
            frame(hovered());
        }
        for want in [0.75, 0.4219, 0.2373] {
            let (ring, bars) = frame(Marks::default());
            assert!((ring[0] - want).abs() < 0.001, "{ring:?} for {want}");
            assert_eq!(ring, bars);
        }
        // Selected on the way out: the selection's one ring, full.
        let selected = Marks {
            rings: vec![hover_ring(wolf, false)],
            ..Marks::default()
        };
        assert_eq!(frame(selected).0, [1.0]);
        for _ in 0..30 {
            frame(Marks::default());
        }
        assert!(frame(Marks::default()).0.is_empty());
    }

    /// 0x00888790: an entry whose entity is gone leaves the list at once.
    #[test]
    fn the_highlight_of_a_gone_entity_ends_at_once() {
        let mut list = Highlights::default();
        let mut marks = Marks {
            rings: vec![hover_ring((0, 7), true)],
            ..Marks::default()
        };
        list.step(&mut marks, 1.0, |_| true);
        assert_eq!(marks.rings.len(), 1);
        let mut empty = Marks::default();
        list.step(&mut empty, 0.01, |_| false);
        assert!(empty.rings.is_empty());
        assert_eq!(list.live((0, 7)), None);
    }

    /// The outline is one pixel up to 1080 rows and grows with the window above (owner 12-23).
    #[test]
    fn the_outline_grows_with_the_window_above_1080_rows() {
        assert_eq!(outline_extra(720), 0.0);
        assert_eq!(outline_extra(1080), 0.0);
        assert_eq!(outline_extra(2160), 1.0);
        assert_eq!((label_pad(1080), label_pad(2160)), (2, 3));
        // One covered pixel: nothing changes at 0, its four neighbours are full at 1.
        let mut cover = vec![0u8; 25];
        cover[12] = 200;
        assert_eq!(widened(&cover, 5, 0.0), cover);
        let wide = widened(&cover, 5, 1.0);
        assert_eq!([wide[7], wide[11], wide[12], wide[13], wide[17]], [200; 5]);
        assert!(wide[6] > 100 && wide[6] < 130, "{}", wide[6]);
        assert_eq!(wide[10], 0);
    }

    /// 0x00888B50: the name stands centred on its point and stays inside the window's margins.
    #[test]
    fn a_label_stands_on_its_point_and_inside_the_margins() {
        let window = (1280, 720);
        assert_eq!(label_corner((640.0, 400.0), (100, 20), window), (590, 380));
        assert_eq!(label_corner((10.0, 400.0), (100, 20), window), (14, 380));
        assert_eq!(
            label_corner((1270.0, 400.0), (100, 20), window),
            (1166, 380)
        );
        assert_eq!(label_corner((640.0, 5.0), (100, 20), window), (590, 72));
    }

    /// 0x00886F10: a single-key curve is the constant-colour branch (`*argument 1 != 0`, or one key
    /// at +0x1c == 1), whatever time is asked for; an empty one draws nothing.
    #[test]
    fn a_one_key_curve_holds_its_colour_at_every_time() {
        let own = Side::Own.keys();
        assert_eq!(
            own.len(),
            1,
            "a category a picked entity takes is a one-key curve"
        );
        for t in [-5.0, 0.0, 0.25, 3.0, 1_000.0] {
            assert_eq!(sample_tint(own, t), [30, 255, 29, 179]);
            assert_eq!(Side::Own.colour_at(t), [30, 255, 29]);
        }
        assert_eq!(sample_tint(&[], 1.0), [0, 0, 0, 0], "no key, no colour");
    }

    /// The engine's keys blend linearly between their times and clamp outside them (0x00886F10's
    /// key lookup `0x00887600` / `0x008874F0`): the sampler a multi-key curve would use.
    #[test]
    fn a_two_key_curve_blends_between_its_keys_and_clamps_outside_them() {
        let keys = [
            TintKey {
                rgba: [0, 0, 0, 255],
                at: 1.0,
            },
            TintKey {
                rgba: [200, 100, 40, 155],
                at: 3.0,
            },
        ];
        assert_eq!(sample_tint(&keys, -4.0), [0, 0, 0, 255], "before the first");
        assert_eq!(sample_tint(&keys, 2.0), [100, 50, 20, 205], "half way");
        assert_eq!(
            sample_tint(&keys, 9.0),
            [200, 100, 40, 155],
            "past the last"
        );
    }

    /// The draw samples the category's curve, and a hover ring and a selection ring of one
    /// category share the colour: the engine has one curve per category (0x00888EA0), not one per
    /// state.
    #[test]
    fn every_ring_of_a_category_takes_the_same_curve_colour() {
        for side in RING_CATEGORIES {
            assert_eq!(side.colour_at(0.0), side.colour_at(8.0));
        }
        assert_ne!(
            Side::Own.colour_at(0.0),
            Side::Hostile.colour_at(0.0),
            "the categories differ"
        );
    }

    /// ringpulse (UI-01-294): the categories 2, 6, 8 and 10 run their dark-bright-dark keys once
    /// per 0.4 s and loop; the bright key is the steady category's colour.
    #[test]
    fn a_pulse_runs_dark_bright_dark_every_four_tenths_of_a_second() {
        for (side, dark, bright) in [
            (Side::PulseGreen, [11, 98, 10], [30, 255, 29]),
            (Side::PulseRed, [98, 10, 10], [255, 43, 43]),
            (Side::PulseYellow, [98, 95, 10], [255, 247, 40]),
            (Side::PulseBlue, [10, 43, 98], [40, 131, 255]),
        ] {
            assert!(side.pulses());
            assert_eq!(side.colour_at(0.0), dark, "{side:?} starts dark");
            assert_eq!(side.colour_at(0.2), bright, "{side:?} bright half way");
            assert_eq!(side.colour_at(0.4), dark, "{side:?} loops");
            assert_eq!(side.colour_at(0.6), bright, "{side:?} second loop");
            assert_eq!(side.rgba_at(0.1)[3], 179, "{side:?} alpha");
            let quarter = side.colour_at(0.1);
            for i in 0..3 {
                let mid = (u16::from(dark[i]) + u16::from(bright[i])) / 2;
                assert!(u16::from(quarter[i]).abs_diff(mid) <= 1, "{side:?} linear");
            }
        }
        for side in RING_CATEGORIES {
            assert!(!side.pulses(), "{side:?} is steady");
        }
        assert_eq!(Side::PulseBlue.relation_name(), "Object");
        assert_eq!(Side::PulseGreen.relation_name(), "Own");
    }

    const RING_CATEGORIES: [Side; 6] = [
        Side::Own,
        Side::OwnBuilding,
        Side::Hostile,
        Side::HostileMonument,
        Side::Object,
        Side::Monument,
    ];

    /// UI-01-294: the keys the constructor `0x008858A0` writes for the categories
    /// 3, 1, 7, 5, 11 and 9 (floats of n/255, alpha 179/255).
    #[test]
    fn each_ring_category_takes_the_constructors_key_colour() {
        let want: [[u8; 3]; 6] = [
            [30, 255, 29],
            [32, 198, 32],
            [255, 43, 43],
            [196, 33, 33],
            [40, 131, 255],
            [33, 103, 198],
        ];
        for (side, rgb) in RING_CATEGORIES.into_iter().zip(want) {
            assert_eq!(side.colour_at(0.0), rgb, "{side:?}");
            assert_eq!(side.keys()[0].rgba[3], 179, "{side:?} alpha");
        }
        // The probes keep naming the relation.
        assert_eq!(Side::HostileMonument.relation_name(), "Hostile");
        assert_eq!(Side::Monument.relation_name(), "Object");
        assert_eq!(Side::OwnBuilding.relation_name(), "Own");
    }

    /// UI-01-299: a figure's ring is not drawn into the overlay (the draped 2-D line
    /// that dropped its points behind an estimated body outline and parted from the floor ring under
    /// it); the scene takes it as a level torus on the figure's own ground, in the category's
    /// colour.
    #[test]
    fn a_figures_ring_is_the_scenes_not_the_overlays() {
        let marks = Marks {
            rings: vec![SceneRing {
                entity: None,
                live: 1.0,
                circle: Circle {
                    at: [10.0, 20.0],
                    radius: 0.5,
                    side: Side::Own,
                    hover: false,
                },
                ground: 3.0,
                lift: crate::effects::ring::RING_LIFT,
            }],
            ..Marks::default()
        };
        assert!(marks.is_empty(), "the overlay has nothing to draw");
        let rings = marks.scene_rings();
        assert_eq!(rings.len(), 1);
        assert_eq!(rings[0].at, [10.0, 20.0, 3.0]);
        assert_eq!(rings[0].radius, 0.5);
        assert_eq!(rings[0].rgba, Side::Own.keys()[0].rgba);
        assert_eq!(rings[0].lift, 0.1);
    }

    #[test]
    fn div_255_matches_every_u8_product() {
        for x in 0u32..0x10000 {
            assert_eq!(div_255(x), x / 255, "x = {x}");
        }
    }

    fn flat() -> HeightGrid {
        HeightGrid::new(64, vec![0; 64 * 64])
    }

    /// A span filled at every alpha, the opaque one written straight (perf-r68), leaves the bytes
    /// of the per-pixel blend (`plot`) over any background.
    #[test]
    fn fill_rect_matches_the_per_pixel_blend_at_every_alpha() {
        let (w, h) = (16, 4);
        for alpha in [0u8, 1, 127, 128, 200, 254, 255] {
            for colour in [[0, 0, 0], [255, 255, 255], [130, 192, 128], [1, 254, 77]] {
                let mut a = Overlay::new(w, h);
                let mut b = Overlay::new(w, h);
                for (i, px) in a.rgba8.iter_mut().enumerate() {
                    *px = (i * 37 % 256) as u8;
                }
                b.rgba8.clone_from(&a.rgba8);
                a.fill_rect(-2, 1, 20, 2, colour, alpha);
                for y in 1..3 {
                    for x in -2..18 {
                        b.plot(x, y, colour, alpha);
                    }
                }
                assert!(a.rgba8 == b.rgba8, "alpha {alpha}, colour {colour:?}");
            }
        }
    }

    /// A quad with corners far outside the overlay fills exactly the rows the overlay holds -
    /// the same pixels as clipping them by hand - and asks for no row outside it, at once. A
    /// corner near the eye plane gave a range of millions of rows and froze the frame
    /// (2026-12-12 audit); the old loop walked every row of that range.
    #[test]
    fn fill_quad_clips_its_scanlines_to_the_overlay() {
        let (w, h) = (9u32, 7u32);
        let quad = [(2.0, -1.0e8), (6.0, -1.0e8), (6.0, 1.0e8), (2.0, 1.0e8)];
        let mut ours = Overlay::new(w, h);
        let started = std::time::Instant::now();
        ours.fill_quad(quad, [200, 40, 10], 180);
        let took = started.elapsed();
        let mut reference = Overlay::new(w, h);
        for y in 0..h as i32 {
            reference.fill_rect(2, y, 4, 1, [200, 40, 10], 180);
        }
        assert!(ours.rgba8 == reference.rgba8, "the same pixels, row by row");
        for &(x0, y0, x1, y1) in &ours.dirty {
            assert!(
                x0 < x1 && y0 < y1 && x1 <= w && y1 <= h,
                "{x0},{y0}..{x1},{y1}"
            );
        }
        // 2e8 rows would take seconds at the least; the clamped loop takes a few.
        assert!(
            took < std::time::Duration::from_secs(2),
            "the far rows are not walked: {took:?}"
        );
        // A quad wholly outside touches nothing.
        let mut off = Overlay::new(w, h);
        off.fill_quad(
            [(2.0, -2.0e8), (6.0, -2.0e8), (6.0, -1.0e8), (2.0, -1.0e8)],
            [0, 0, 0],
            255,
        );
        assert!(off.dirty.is_empty());
        assert!(off.rgba8.iter().all(|&b| b == 0));
    }

    /// A corner the projection could not place is not drawn. (On the old code an infinite x
    /// turned the edge maths into an unbounded span and filled the row; an infinite y was
    /// walked as ~2^31 rows.)
    #[test]
    fn fill_quad_of_a_non_finite_corner_draws_nothing() {
        let good = [(0.0, 0.0), (6.0, 0.0), (6.0, 6.0), (0.0, 6.0)];
        let mut finite = Overlay::new(8, 8);
        finite.fill_quad(good, [255, 0, 0], 255);
        assert!(!finite.dirty.is_empty(), "the finite quad does draw");
        let mut o = Overlay::new(8, 8);
        let mut p = good;
        p[2] = (f32::INFINITY, 3.0);
        o.fill_quad(p, [255, 0, 0], 255);
        assert!(o.dirty.is_empty(), "an infinite x is not drawn");
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            for at in 0..4 {
                let mut p = good;
                p[at] = (bad, p[at].1);
                o.fill_quad(p, [255, 0, 0], 255);
                let mut p = good;
                p[at] = (p[at].0, bad);
                o.fill_quad(p, [255, 0, 0], 255);
            }
        }
        assert!(o.dirty.is_empty(), "no non-finite corner is drawn");
        assert!(o.rgba8.iter().all(|&b| b == 0));
    }

    /// The bar drawn without the layers its opaque part hides (perf-r68) leaves the same bytes as
    /// the three stacked fills, over a varied background, partly off the picture, at every fill.
    #[test]
    fn health_bar_equals_the_three_layers() {
        let mut seed = 0x2545_f491_u32;
        let mut next = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            seed >> 8
        };
        let (w, h) = (70, 40);
        for case in 0..60 {
            let mut back = Overlay::new(w, h);
            for _ in 0..12 {
                let (x, y) = ((next() % 80) as i32 - 5, (next() % 50) as i32 - 5);
                let (bw, bh) = ((next() % 30) as i32, (next() % 20) as i32);
                let colour = [
                    (next() % 256) as u8,
                    (next() % 256) as u8,
                    (next() % 256) as u8,
                ];
                back.fill_rect(x, y, bw, bh, colour, (next() % 256) as u8);
            }
            let (x0, y0) = ((next() % 90) as i32 - 10, (next() % 60) as i32 - 10);
            let (full, hh) = (12 + (next() % 50) as i32, 3 + (next() % 10) as i32);
            let filled = (next() % (full as u32 + 1)) as i32;
            let life = life_colour((next() % 101) as f32 / 100.0);
            let mut reference = Overlay::new(w, h);
            reference.rgba8.clone_from(&back.rgba8);
            reference.fill_rect(x0 - 1, y0 - 1, full + 2, hh + 2, [10, 10, 10], 200);
            reference.fill_rect(x0, y0, full, hh, [48, 48, 48], 180);
            reference.fill_rect(x0, y0, filled, hh, life, 255);
            let mut ours = Overlay::new(w, h);
            ours.rgba8.clone_from(&back.rgba8);
            ours.health_bar((x0, y0), (full, hh), filled, life, 1.0);
            assert!(
                ours.rgba8 == reference.rgba8,
                "case {case}: bar at ({x0}, {y0}) {full}x{hh}, {filled} filled"
            );
            let covered = |o: &Overlay| union_box(o.dirty.iter().copied());
            assert_eq!(
                covered(&ours),
                covered(&reference),
                "case {case}: same drawn box"
            );
        }
    }

    /// The clear/upload list (perf-r68): every input box lies inside one output box, the output
    /// boxes neither overlap nor touch, and boxes far apart stay apart instead of becoming
    /// their union.
    #[test]
    fn merged_dirty_covers_every_box_and_keeps_far_boxes_apart() {
        let mut boxes = Vec::new();
        // Forty "health bars" in two rows far apart, each of three touching rectangles.
        for i in 0..40u32 {
            let (x, y) = (10 + (i % 20) * 90, 20 + (i / 20) * 600);
            boxes.push((x, y, x + 40, y + 6));
            boxes.push((x + 1, y + 1, x + 30, y + 5));
            boxes.push((x + 40, y, x + 44, y + 6));
        }
        boxes.push((5, 5, 5, 9)); // empty: dropped
        let out = merged_dirty(&boxes);
        assert_eq!(out.len(), 40, "one box per bar: {out:?}");
        for b in boxes.iter().filter(|b| b.0 < b.2 && b.1 < b.3) {
            assert!(
                out.iter()
                    .any(|o| o.0 <= b.0 && o.1 <= b.1 && b.2 <= o.2 && b.3 <= o.3),
                "{b:?} is covered"
            );
        }
        for (i, a) in out.iter().enumerate() {
            for b in out.iter().skip(i + 1) {
                assert!(
                    !(a.0 <= b.2 && b.0 <= a.2 && a.1 <= b.3 && b.1 <= a.3),
                    "{a:?} and {b:?} were left touching"
                );
            }
        }
        let area: u32 = out.iter().map(|b| (b.2 - b.0) * (b.3 - b.1)).sum();
        assert!(area < 40 * 44 * 6 + 1, "area {area}");
        // More than the cap apart: the union.
        let many: Vec<_> = (0..(DIRTY_CAP as u32 + 1))
            .map(|i| (i * 10, 0, i * 10 + 2, 2))
            .collect();
        assert_eq!(
            merged_dirty(&many),
            vec![(0, 0, DIRTY_CAP as u32 * 10 + 2, 2)]
        );
    }

    /// A reused overlay starts transparent exactly as a fresh one (perf4-r40's pool, now
    /// cycling through the window's layer drop, perf2-r45).
    #[test]
    fn a_recycled_overlay_starts_transparent() {
        // through the Drop only
        {
            let mut out = Overlay::new(50, 30);
            out.fill_rect(3, 4, 20, 9, [9, 200, 30], 255);
            let dirty = out.dirty.clone();
            drop(out);
            let out = Overlay::new(50, 30);
            let nz: Vec<(usize, u8)> = out
                .rgba8
                .iter()
                .enumerate()
                .filter(|(_, b)| **b != 0)
                .map(|(i, b)| (i, *b))
                .take(24)
                .collect();
            assert!(
                out.rgba8.iter().all(|b| 0 == *b),
                "drop-cycled buffer transparent; dirty {dirty:?} first stale {nz:?}"
            );
        }
        // through the layer's drop
        for it in 0..3 {
            let mut out = Overlay::new(50, 30);
            let nz: Vec<String> = out
                .rgba8
                .iter()
                .enumerate()
                .filter(|(_, b)| **b != 0)
                .map(|(i, _)| format!("{}@{},{}", i, i / 4 % 50, i / 4 / 50))
                .take(12)
                .collect();
            assert!(
                out.rgba8.iter().all(|b| 0 == *b),
                "starts transparent (iter {it}) at {:?}",
                nz
            );
            out.fill_rect(3, 4, 20, 9, [9, 200, 30], 255);
            out.fill_rect(49, 29, 1, 1, [128, 0, 0], 128);
            let layer = out.into_layer().unwrap();
            assert_eq!(layer.frame.rgba8.len(), 50 * 30 * 4);
            drop(layer); // the window's drop recycles the buffer with its clear list
        }
        let other = Overlay::new(50, 30);
        assert!(other.rgba8.iter().all(|b| 0 == *b));
        let _ = Overlay::new(51, 30);
        // A covering layer's buffer (the cloak's veil: every pixel drawn) recycles with the
        // whole picture as its clear list — the next overlay starts transparent all the same
        // (the ghost the first cut left in the top bar: the veil's pixels survived in the
        // persistent marks texture wherever the marks never reached).
        {
            let veil = crate::ui_window::MarksLayer::covering(crate::gpu::Frame {
                width: 50,
                height: 30,
                rgba8: vec![255; 50 * 30 * 4],
            });
            drop(veil);
            let out = Overlay::new(50, 30);
            assert!(
                out.rgba8.iter().all(|b| 0 == *b),
                "a covering layer's buffer recycles cleared"
            );
        }
    }

    /// The layer carries the whole picture (zero copy) and an upload box that covers every
    /// plotted pixel; an overlay that drew nothing gives no layer.
    #[test]
    fn the_layer_is_the_whole_picture_and_its_upload_box_covers_the_marks() {
        let mut out = Overlay::new(60, 40);
        out.fill_rect(10, 5, 8, 3, [200, 100, 50], 200);
        out.fill_rect(30, 20, 1, 1, [0, 255, 0], 255);
        let whole = {
            let mut copy = Overlay::new(60, 40);
            copy.fill_rect(10, 5, 8, 3, [200, 100, 50], 200);
            copy.fill_rect(30, 20, 1, 1, [0, 255, 0], 255);
            copy.into_frame()
        };
        let layer = out.into_layer();
        assert!(layer.is_some(), "something was drawn");
        let Some(layer) = layer else {
            return;
        };
        assert_eq!(
            (layer.frame.width, layer.frame.height),
            (60, 40),
            "the layer is the whole picture, zero copy"
        );
        assert_eq!(&*layer.frame.rgba8, &*whole.rgba8, "same pixels");
        let drawn = layer.drawn;
        let inside = |x: u32, y: u32| {
            x >= drawn.x.max(0) as u32
                && x < drawn.x as u32 + drawn.w
                && y >= drawn.y.max(0) as u32
                && y < drawn.y as u32 + drawn.h
        };
        for (i, px) in whole.rgba8.as_chunks::<4>().0.iter().enumerate() {
            if px[3] > 0 {
                let (x, y) = (i as u32 % 60, i as u32 / 60);
                assert!(
                    inside(x, y),
                    "plotted pixel ({x},{y}) outside the upload box"
                );
            }
        }
        assert!(Overlay::new(8, 8).into_layer().is_none());
    }

    /// The upload scheme's invariant over the pooled buffer: a window that applies the union
    /// of the previous frame's drawn box and this frame's to a persistent texture always
    /// shows exactly the frame's picture — including what a previous frame drew and this
    /// frame undrew, and what a second overlay user (the developer menu) left in the texture
    /// while it held the pooled buffer.
    #[test]
    fn the_window_texture_stays_equal_to_the_overlay_over_frames() {
        let mut texture: Vec<u8> = Vec::new();
        let mut held = (0, 0);
        let mut prev: Option<crate::hud::Rect> = None;
        for frame in 0..6u32 {
            let mut out = Overlay::new(60, 40);
            let (mx, my) = (frame * 7 % 40 + 2, frame * 5 % 20 + 2);
            out.fill_rect(mx as i32, my as i32, 12, 9, [200, 100, 50], 200);
            let buffer = out.rgba8.clone();
            let layer = out.into_layer().unwrap(); // the frame drew marks
            let (w, h) = (layer.frame.width, layer.frame.height);
            if held != (w, h) {
                held = (w, h);
                texture = vec![0; (w * h * 4) as usize];
                prev = None; // a fresh texture holds nothing
            }
            let drawn = match prev {
                Some(p) => union_rect(p, layer.drawn),
                None => layer.drawn,
            };
            prev = Some(layer.drawn);
            drop(layer); // the window drops the layer after the upload; the buffer recycles
            let row = w as usize * 4;
            let y0 = drawn.y.max(0) as usize;
            let y1 = (drawn.y as usize + drawn.h as usize).min(h as usize);
            let x0 = drawn.x.max(0) as usize;
            let len = drawn.w as usize * 4;
            for y in y0..y1 {
                let at = y * row + x0 * 4;
                texture[at..at + len].copy_from_slice(&buffer[at..at + len]);
            }
            assert_eq!(texture, buffer, "frame {frame}: the texture diverged");
        }
    }

    /// The lead's regression (perf2-r45's 123-px ghost): a floater's text drawn in one marks
    /// frame must be gone from the window's texture once the marks stop drawing it — even when
    /// a second overlay user (the developer menu) interleaved and the pool handed the marks
    /// overlay a different buffer. The correction set belongs to the texture (the window's
    /// previous upload), not to whichever buffer this frame got.
    #[test]
    fn a_floaters_text_is_gone_from_the_texture_once_the_floater_is_gone() {
        // A small font sheet: every glyph cell a solid ink block, the advance bar on the
        // band's last row (the mask pattern the table reads).
        const SHEET: u32 = 256;
        const COLUMNS: usize = 16;
        const GLYPHS: usize = 96;
        let mut rgba = vec![0u8; (SHEET * SHEET * 4) as usize];
        let cell = SHEET / COLUMNS as u32;
        for index in 0..GLYPHS {
            let column = index % COLUMNS;
            let row = index / COLUMNS;
            let x0 = (column as u32) * cell;
            let y0 = (row as u32) * cell;
            for dy in 2..6u32 {
                for dx in 2..7u32 {
                    let at = (((y0 + dy) * SHEET + x0 + dx) * 4) as usize;
                    rgba[at + 3] = 255;
                }
            }
            let y = y0 + cell - 1;
            for step in 0..6u32 {
                let at = ((y * SHEET + x0 + step) * 4) as usize;
                rgba[at + 3] = 255;
            }
        }
        let atlas = crate::hud::FontAtlas::from_rgba("synthetic", SHEET, SHEET, &rgba).unwrap();
        let heights = flat();
        let view = StdCamera::at_cell(20, 20).view(&heights);
        // The window's marks texture and its previous-upload box, as the presenter holds them.
        let mut texture: Vec<u8> = Vec::new();
        let prev: Option<crate::hud::Rect>;
        let apply = |texture: &mut Vec<u8>, buffer: &[u8], w: u32, rect: crate::hud::Rect| {
            let row = w as usize * 4;
            let y0 = rect.y.max(0) as usize;
            let y1 = (rect.y as usize + rect.h as usize).min(texture.len() / row);
            let x0 = rect.x.max(0) as usize;
            let len = rect.w as usize * 4;
            for y in y0..y1 {
                let at = y * row + x0 * 4;
                texture[at..at + len].copy_from_slice(&buffer[at..at + len]);
            }
        };
        // Frame 1: a floater's "6" rises from a figure near the top of the view.
        let text_at;
        {
            let mut out = Overlay::new(400, 300);
            let marks = Marks {
                floaters: vec![Floater {
                    at: [20.0 * 1.4, 20.0 * 1.4, 6.0],
                    text: "6".to_string(),
                    age: 0.2,
                    colour: [222, 104, 96],
                    rise: DAMAGE_RISE,
                    fades: true,
                }],
                ..Marks::default()
            };
            marks.draw(&view, &heights, &mut out, Some(&atlas));
            let any = out.rgba8.as_chunks::<4>().0.iter().any(|px| px[3] > 0);
            assert!(any, "the floater drew ink");
            // Where the ink sits (the simulated window needs the box).
            let layer = out.into_layer().unwrap();
            let (w, h) = (layer.frame.width, layer.frame.height);
            if texture.len() != (w * h * 4) as usize {
                texture = vec![0; (w * h * 4) as usize];
            }
            let buffer = layer.frame.rgba8.clone();
            apply(&mut texture, &buffer, w, layer.drawn);
            prev = Some(layer.drawn);
            text_at = layer.drawn;
            drop(layer);
        }
        // Frame 2: the developer menu's overlay interleaves and takes the pooled buffer; its
        // picture goes to the top texture slot, not the marks one.
        {
            let mut out = Overlay::new(400, 300);
            out.fill_rect(150, 150, 40, 12, [20, 20, 20], 200);
            let layer = out.into_layer().unwrap();
            drop(layer); // its upload belongs to the top slot; the marks texture is untouched
        }
        // Frame 3: the floater is gone; a ring shows elsewhere. The marks texture must lose
        // the "6".
        {
            let mut out = Overlay::new(400, 300);
            let marks = Marks {
                circles: vec![Circle {
                    at: [26.0 * 1.4, 20.0 * 1.4],
                    radius: 2.0,
                    side: Side::Own,
                    hover: false,
                }],
                ..Marks::default()
            };
            marks.draw(&view, &heights, &mut out, None);
            let layer = out.into_layer().unwrap();
            let (w, h) = (layer.frame.width, layer.frame.height);
            assert_eq!(texture.len(), (w * h * 4) as usize);
            let buffer = layer.frame.rgba8.clone();
            // The window's correction: the previous drawn box union this one's.
            let upload = union_rect(prev.unwrap(), layer.drawn);
            apply(&mut texture, &buffer, w, upload);
            drop(layer);
            // Every texel the "6" touched is transparent again.
            let row = w as usize * 4;
            for y in text_at.y.max(0) as usize..(text_at.y as usize + text_at.h as usize) {
                for x in text_at.x.max(0) as usize..(text_at.x as usize + text_at.w as usize) {
                    let at = y * row + x * 4;
                    assert!(
                        texture[at + 3] == 0,
                        "the floater's texel at ({x},{y}) survived in the texture"
                    );
                }
            }
        }
    }

    #[test]
    fn a_circle_draws_a_ring_not_a_disc() {
        let heights = flat();
        let view = StdCamera::at_cell(20, 20).view(&heights);
        let mut out = Overlay::new(400, 300);
        let marks = Marks {
            circles: vec![Circle {
                at: [20.0 * 1.4, 20.0 * 1.4],
                radius: 2.0,
                side: Side::Own,
                hover: false,
            }],
            ..Marks::default()
        };
        marks.draw(&view, &heights, &mut out, None);
        let lit = (0..300u32)
            .flat_map(|y| (0..400u32).map(move |x| (x, y)))
            .filter(|(x, y)| out.pixel(*x, *y).is_some_and(|p| p[3] > 0))
            .count();
        assert!(lit > 40, "the ring has pixels");
        // The middle of the ring (the view centres on the cell) stays empty.
        assert_eq!(out.pixel(200, 150).unwrap()[3], 0);
    }

    #[test]
    fn a_bar_fills_by_the_life_ratio_and_goes_green_to_red() {
        assert!(life_colour(1.0)[1] > life_colour(1.0)[0]);
        assert!(life_colour(0.1)[0] > life_colour(0.1)[1]);
        let heights = flat();
        let view = StdCamera::at_cell(20, 20).view(&heights);
        let count = |ratio: f32| {
            let mut out = Overlay::new(400, 300);
            Marks {
                bars: vec![Bar {
                    at: [20.0 * 1.4, 20.0 * 1.4, 2.0],
                    ratio,
                    side: Side::Own,
                    reason: BarReason::Selected,
                    half: BAR_HALF_FIGURE,
                    entity: None,
                    hover: false,
                    live: 1.0,
                }],
                // The fill is what is measured: `Always` draws the bar at full life too (the
                // default level shows no bar then).
                gate: BarGate {
                    level: HealthBars::Always,
                    reveal_held: false,
                },
                ..Marks::default()
            }
            .draw(&view, &heights, &mut out, None);
            (0..300u32)
                .flat_map(|y| (0..400u32).map(move |x| (x, y)))
                .filter(|(x, y)| out.pixel(*x, *y).is_some_and(|p| p[3] == 255))
                .count()
        };
        assert!(count(1.0) > count(0.5));
        assert!(count(0.5) > count(0.0));
    }

    /// A selected group on flat ground: `n` rings with a bar and a body each, 34 more bodies
    /// (scenery) around them, all within `spread` cells of the view's centre (O2-5).
    fn group_scene(n: usize, spread: f32) -> Marks {
        let mut seed = 0x9E37_79B9u32;
        let mut next = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        let centre = 20.0 * 1.4;
        let mut marks = Marks::default();
        for _ in 0..n {
            let at = [
                centre + (next() - 0.5) * 2.0 * spread * 1.4,
                centre + (next() - 0.5) * 2.0 * spread * 1.4,
            ];
            marks.circles.push(Circle {
                at,
                radius: 0.7,
                side: Side::Own,
                hover: false,
            });
            marks.bars.push(Bar {
                at: [at[0], at[1], 2.0],
                ratio: next(),
                side: Side::Own,
                reason: BarReason::Selected,
                half: BAR_HALF_FIGURE,
                entity: None,
                hover: false,
                live: 1.0,
            });
            marks
                .occluders
                .push(Occluder::column([at[0], at[1], 0.0], 2.0, 0.45));
        }
        for _ in 0..34 {
            let at = [
                centre + (next() - 0.5) * 2.0 * spread * 1.4,
                centre + (next() - 0.5) * 2.0 * spread * 1.4,
            ];
            marks
                .occluders
                .push(Occluder::column([at[0], at[1], 0.0], 2.5, 0.6));
        }
        marks
    }

    /// O2-5: a selected group of 60 (ring, bar and body each) is a small part of a frame. The
    /// bound is far above what a slow machine needs (about 1 ms here at 1280x720) and far below
    /// the 34-1,900 ms frames the owner's game showed.
    #[test]
    fn a_selected_group_of_sixty_draws_in_a_small_part_of_a_frame() {
        let heights = flat();
        let view = StdCamera::at_cell(20, 20).view(&heights);
        let marks = group_scene(60, 14.0);
        let mut out = Overlay::new(1280, 720);
        let mut best = f64::MAX;
        for _ in 0..5 {
            best = best.min(
                marks
                    .draw_timed(&view, &heights, &mut out, None, None)
                    .total(),
            );
        }
        assert!(best < 16.0, "60 selected figures took {best:.2} ms");
    }

    /// Per-phase cost of a selected group at two window sizes (the numbers of the O2-5 report):
    /// `cargo test -p sf-render --lib marks::tests::group_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "measurement: prints the per-phase cost of a selected group"]
    fn group_cost_report() {
        let heights = flat();
        let view = StdCamera::at_cell(20, 20).view(&heights);
        for (w, h) in [(1280u32, 720u32), (3840, 2160)] {
            for n in [60usize, 150] {
                let marks = group_scene(n, 14.0);
                let mut out = Overlay::new(w, h);
                let mut best: Option<DrawTimes> = None;
                for _ in 0..7 {
                    let t = marks.draw_timed(&view, &heights, &mut out, None, None);
                    if best.is_none_or(|b| t.total() < b.total()) {
                        best = Some(t);
                    }
                }
                let t = best.unwrap();
                println!(
                    "{w}x{h} {n} figures: total {:.2} ms (occluders {:.2}, rings {:.2}, bars {:.2}, rest {:.2})",
                    t.total(),
                    t.occluders,
                    t.rings,
                    t.bars,
                    t.rest
                );
            }
        }
    }

    /// The line as it was stepped before the clip (perf2-final): one pen disc per pixel of length
    /// along the whole segment, wherever it lies. The reference the clipped line must equal on
    /// every pixel of the window.
    fn line_reference(
        out: &mut Overlay,
        a: (f32, f32),
        b: (f32, f32),
        thick: f32,
        colour: [u8; 3],
        alpha: u8,
    ) {
        let length = (b.0 - a.0).hypot(b.1 - a.1);
        let steps = length.ceil().max(1.0) as i32;
        let r = (thick * 0.5).max(0.5);
        let rr = r * r + 0.5;
        let lo = (-r).floor() as i32;
        let hi = r.ceil() as i32;
        let rows: Vec<(i32, i32)> = (lo..=hi)
            .filter_map(|dy| {
                let rest = rr - (dy * dy) as f32;
                (rest >= 0.0).then(|| (dy, rest.sqrt() as i32))
            })
            .collect();
        let strength = u32::from(alpha);
        let premul = [
            div_255(u32::from(colour[0]) * strength),
            div_255(u32::from(colour[1]) * strength),
            div_255(u32::from(colour[2]) * strength),
        ];
        let inv = 255 - strength;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let (cx, cy) = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
            let ix = cx.round() as i32;
            let iy = cy.round() as i32;
            for (dy, dxmax) in &rows {
                out.blend_span(iy + dy, ix - dxmax, ix + dxmax, premul, strength, inv);
            }
        }
    }

    /// O2-5: one frame took 1.9 s with 60 figures selected. A segment with an end far off the
    /// window stepped once per pixel of its whole length; only the part inside the window (and
    /// the pen's reach) can touch a pixel.
    #[test]
    fn a_segment_with_an_end_far_off_screen_costs_its_visible_part_only() {
        let mut out = Overlay::new(400, 300);
        let started = std::time::Instant::now();
        out.line((10.0, 10.0), (3.0e7, 10.0), 2.0, [200, 100, 50], 200);
        out.line((-4.0e7, 150.0), (200.0, 160.0), 2.0, [200, 100, 50], 200);
        let spent = started.elapsed();
        assert!(
            spent < std::time::Duration::from_millis(50),
            "two far segments took {spent:?}"
        );
        assert!(
            out.pixel(11, 10).is_some_and(|p| p[3] > 0),
            "the visible part is drawn"
        );
        assert!(
            out.pixel(199, 160).is_some_and(|p| p[3] > 0),
            "the visible part is drawn"
        );
    }

    /// The clip changes no pixel: segments inside, across and around the window, thin and thick,
    /// equal the unclipped stepping over the whole overlay.
    #[test]
    fn the_clipped_line_draws_the_pixels_of_the_unclipped_stepping() {
        let mut seed = 0x2545_F491u32;
        let mut next = move |lo: f32, hi: f32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            lo + (seed >> 8) as f32 / (1u32 << 24) as f32 * (hi - lo)
        };
        for case in 0..300 {
            let (w, h) = (97u32, 61u32);
            let span = if case % 3 == 0 { 400.0 } else { 100.0 };
            let a = (next(-span, span), next(-span, span));
            let b = (next(-span, span), next(-span, span));
            let thick = [0.5f32, 1.2, 1.8, 3.0, 7.0][case % 5];
            let alpha = [255u8, 150, 60][case % 3];
            let mut fast = Overlay::new(w, h);
            let mut slow = Overlay::new(w, h);
            fast.line(a, b, thick, [90, 200, 120], alpha);
            line_reference(&mut slow, a, b, thick, [90, 200, 120], alpha);
            assert_eq!(
                fast.rgba8, slow.rgba8,
                "case {case}: {a:?} -> {b:?} thick {thick}"
            );
        }
    }

    /// A ring whose near side lies between the eye and the near plane: its vertices in front of
    /// the eye but closer than the plane project to coordinates millions of pixels out. They are
    /// clipped in 3-D against the near plane first, so the ring costs what its visible part costs
    /// and still shows that part.
    #[test]
    fn a_ring_across_the_near_plane_is_clipped_and_cheap() {
        let heights = flat();
        let eye = Vec3::new(50.0, 50.0, 1.0);
        let view = View {
            eye,
            forward: Vec3::new(1.0, 0.0, 0.0),
            right: Vec3::new(0.0, -1.0, 0.0),
            up: Vec3::new(0.0, 0.0, 1.0),
            view_angles: None,
        };
        // Centre a hair in front of the eye's plane: half of the ring is behind the eye, a
        // sliver lies between the eye and the near plane, the rest is in view.
        let ring = Circle {
            at: [eye.x + 0.0004, eye.y],
            radius: 6.0,
            side: Side::Own,
            hover: false,
        };
        let mut out = Overlay::new(400, 300);
        let started = std::time::Instant::now();
        Marks {
            circles: vec![ring],
            ..Marks::default()
        }
        .draw(&view, &heights, &mut out, None);
        let spent = started.elapsed();
        assert!(
            spent < std::time::Duration::from_millis(30),
            "the ring took {spent:?}"
        );
        let lit = (0..300u32)
            .flat_map(|y| (0..400u32).map(move |x| (x, y)))
            .filter(|(x, y)| out.pixel(*x, *y).is_some_and(|p| p[3] > 0))
            .count();
        assert!(
            lit > 20,
            "the far arc of the ring in view is drawn ({lit} pixels)"
        );
    }

    #[test]
    fn the_bars_of_a_fight_are_the_default_levels_bars() {
        // `When hurt` (the default) draws the bar of a figure whose life is below its maximum
        // (selected, fighting or neither) and none at full life; `Always` draws every collected
        // bar, `Never` none.
        let sel = Bar {
            at: [0.0; 3],
            ratio: 1.0,
            side: Side::Own,
            reason: BarReason::Selected,
            half: BAR_HALF_FIGURE,
            entity: None,
            hover: false,
            live: 1.0,
        };
        let fight = Bar {
            reason: BarReason::Fight,
            ..sel
        };
        let hurt = Bar {
            ratio: 0.4,
            reason: BarReason::Hurt,
            ..sel
        };
        let gate = BarGate::default();
        assert_eq!(gate.level, HealthBars::WhenHurt);
        // At full life (ratio 1.0) the selected and the fighting figure show no bar; a wound
        // brings it, whatever the reason.
        assert!(!gate.shows(&sel) && !gate.shows(&fight));
        assert!(gate.shows(&hurt));
        let wounded = |reason| Bar {
            ratio: 0.99,
            reason,
            ..sel
        };
        assert!(
            gate.shows(&wounded(BarReason::Selected)) && gate.shows(&wounded(BarReason::Fight))
        );
        let always = BarGate {
            level: HealthBars::Always,
            ..gate
        };
        assert!(always.shows(&sel) && always.shows(&fight) && always.shows(&hurt));
        let never = BarGate {
            level: HealthBars::Never,
            ..gate
        };
        assert!(!never.shows(&sel) && !never.shows(&fight) && !never.shows(&hurt));
        // `On key` draws only while the reveal key is held, whatever the reason.
        let on_key = BarGate {
            level: HealthBars::OnKey,
            reveal_held: false,
        };
        assert!(!on_key.shows(&hurt));
        assert!(BarGate {
            reveal_held: true,
            ..on_key
        }
        .shows(&hurt));
    }

    #[test]
    fn the_health_bar_level_decides_which_bars_are_drawn() {
        // The `HealthBars` row (ours, UI-01-43): `Always` draws every bar, `When hurt` (the
        // default) is today's rule, `On key` draws them only while the reveal key is held and
        // `Never` draws none - and a figure's ring stays without its bar.
        let heights = flat();
        let view = StdCamera::at_cell(20, 20).view(&heights);
        let bar = |reason| Bar {
            at: [20.0 * 1.4, 20.0 * 1.4, 2.0],
            ratio: 0.5,
            side: Side::Own,
            reason,
            half: BAR_HALF_FIGURE,
            entity: None,
            hover: false,
            live: 1.0,
        };
        let draw = |gate: BarGate, bars: Vec<Bar>| {
            let mut out = Overlay::new(400, 300);
            let marks = Marks {
                bars: bars.clone(),
                gate,
                ..Marks::default()
            };
            if gate.level == HealthBars::Never {
                // A bar the level hides is no mark at all (the overlay is not even made).
                assert!(marks.is_empty());
            }
            marks.draw(&view, &heights, &mut out, None);
            lit(&out).len()
        };
        let gate = |level, reveal_held| BarGate { level, reveal_held };
        let both = || vec![bar(BarReason::Selected), bar(BarReason::Fight)];
        // Always: both bars.
        assert!(draw(gate(HealthBars::Always, false), both()) > 0);
        // The default, the owner's rule: the selected figure's bar, a fighter's and a wounded
        // figure's (plus today's selected/hovered/fighting figures).
        assert_eq!(
            draw(gate(HealthBars::WhenHurt, false), both()),
            draw(gate(HealthBars::Always, false), both())
        );
        assert_eq!(
            draw(
                gate(HealthBars::WhenHurt, false),
                vec![bar(BarReason::Fight)]
            ),
            draw(gate(HealthBars::Always, false), vec![bar(BarReason::Fight)])
        );
        assert!(
            draw(
                gate(HealthBars::WhenHurt, false),
                vec![bar(BarReason::Hurt)]
            ) > 0
        );
        assert_eq!(HealthBars::default(), HealthBars::WhenHurt);
        // Never: nothing.
        assert_eq!(draw(gate(HealthBars::Never, true), both()), 0);
        // On key: nothing while the key is up, both while it is held.
        assert_eq!(draw(gate(HealthBars::OnKey, false), both()), 0);
        assert_eq!(
            draw(gate(HealthBars::OnKey, true), both()),
            draw(gate(HealthBars::Always, false), both())
        );
        // A figure in a fight alone is a mark only while its bar shows; the ring is not touched.
        let ring = Circle {
            at: [20.0 * 1.4, 20.0 * 1.4],
            radius: 2.0,
            side: Side::Own,
            hover: false,
        };
        let mut out = Overlay::new(400, 300);
        let marks = Marks {
            circles: vec![ring],
            bars: vec![bar(BarReason::Fight)],
            gate: gate(HealthBars::Never, false),
            ..Marks::default()
        };
        assert!(!marks.is_empty());
        marks.draw(&view, &heights, &mut out, None);
        assert!(!lit(&out).is_empty());
    }

    #[test]
    fn the_overlay_goes_under_a_hud_pixel_only_where_it_is_transparent() {
        let mut out = Overlay::new(2, 1);
        out.plot(0, 0, [200, 0, 0], 255);
        out.plot(1, 0, [200, 0, 0], 255);
        let mut hud = Frame {
            width: 2,
            height: 1,
            rgba8: vec![0, 0, 90, 255, 0, 0, 0, 0],
        };
        out.under(&mut hud);
        assert_eq!(hud.rgba8[..4], [0, 0, 90, 255]);
        assert_eq!(hud.rgba8[4..], [200, 0, 0, 255]);
    }

    fn lit(out: &Overlay) -> Vec<(u32, u32, [u8; 4])> {
        (0..out.height())
            .flat_map(|y| (0..out.width()).map(move |x| (x, y)))
            .filter_map(|(x, y)| out.pixel(x, y).filter(|p| p[3] > 0).map(|p| (x, y, p)))
            .collect()
    }

    #[test]
    fn a_figure_in_front_hides_the_back_of_its_ring() {
        let heights = flat();
        let view = StdCamera::at_cell(20, 20).view(&heights);
        let at = [20.0 * 1.4, 20.0 * 1.4];
        let ring = Circle {
            at,
            radius: 2.0,
            side: Side::Own,
            hover: false,
        };
        let draw = |occluders: Vec<Occluder>| {
            let mut out = Overlay::new(400, 300);
            Marks {
                circles: vec![ring],
                occluders,
                ..Marks::default()
            }
            .draw(&view, &heights, &mut out, None);
            lit(&out).len()
        };
        let open = draw(Vec::new());
        let body = Occluder::column([at[0] + 2.5, at[1], 0.0], 3.0, 0.8);
        // A body standing on the ring's east side hides the part of the ring behind it.
        assert!(draw(vec![body]) < open);
    }

    #[test]
    fn an_object_occluder_hides_the_back_of_its_ring() {
        let heights = flat();
        let view = StdCamera::at_cell(20, 20).view(&heights);
        let at = [20.0 * 1.4, 20.0 * 1.4];
        let ring = Circle {
            at,
            radius: 2.0,
            side: Side::Object,
            hover: false,
        };
        let draw = |occluders: Vec<Occluder>| {
            let mut out = Overlay::new(400, 300);
            Marks {
                circles: vec![ring],
                occluders,
                ..Marks::default()
            }
            .draw(&view, &heights, &mut out, None);
            lit(&out).len()
        };
        let open = draw(Vec::new());
        let body = Occluder::column([at[0], at[1], 0.0], 4.0, 1.5);
        // The object's own body hides the part of the ring behind it, but the front arc stays.
        let occluded = draw(vec![body]);
        assert!(occluded < open, "the body hides ring fragments");
        assert!(occluded > 0, "the front arc of the ring stays visible");
    }

    #[test]
    fn an_occluder_clear_of_the_rings_eye_cone_changes_no_pixel() {
        let heights = flat();
        let view = StdCamera::at_cell(20, 20).view(&heights);
        let at = [20.0 * 1.4, 20.0 * 1.4];
        let draw = |occluders: Vec<Occluder>| {
            let mut out = Overlay::new(400, 300);
            Marks {
                circles: vec![Circle {
                    at,
                    radius: 2.0,
                    side: Side::Own,
                    hover: false,
                }],
                occluders,
                ..Marks::default()
            }
            .draw(&view, &heights, &mut out, None);
            let mut picture: Vec<(u32, u32, [u8; 4])> = lit(&out).into_iter().collect();
            picture.sort_by_key(|(x, y, _)| (*x, *y));
            picture
        };
        let open = draw(Vec::new());
        // A body off to the side of the whole ring, and one beyond it (deeper than every ring
        // point): neither can cover a ring pixel, so both draws keep every pixel of the ring.
        let side = Occluder::column([at[0] + 14.0, at[1] + 14.0, 0.0], 3.0, 0.8);
        let beyond = Occluder::column([at[0], at[1] + 40.0, 0.0], 3.0, 0.8);
        for body in [side, beyond] {
            assert_eq!(
                draw(vec![body]),
                open,
                "a far occluder changes no ring pixel"
            );
        }
    }

    #[test]
    fn an_off_centre_ring_is_still_hidden_by_its_body() {
        // The regression the screen-space test fixed: the first cut measured the occluder
        // against the view's central ray, so a ring away from the screen's centre lost its
        // hiding. Here the ring stands to the side of the camera target (off centre), and the
        // body on its far side must still take the back arc out.
        let heights = flat();
        let view = StdCamera::at_cell(20, 20).view(&heights);
        let at = [24.0 * 1.4, 20.0 * 1.4];
        let ring = Circle {
            at,
            radius: 2.0,
            side: Side::Own,
            hover: false,
        };
        let draw = |occluders: Vec<Occluder>| {
            let mut out = Overlay::new(640, 400);
            Marks {
                circles: vec![ring],
                occluders,
                ..Marks::default()
            }
            .draw(&view, &heights, &mut out, None);
            lit(&out).len()
        };
        let open = draw(Vec::new());
        let body = Occluder::column([at[0], at[1], 0.0], 3.0, 0.8);
        let occluded = draw(vec![body]);
        assert!(
            occluded < open,
            "an off-centre ring still hides its back arc"
        );
        assert!(occluded > 0, "the front arc stays");
    }

    /// A body of revolution around its origin, `(height, radius)` rings from the feet up. The
    /// rings are dense (2 cm), so its projected silhouette is the picture the ring must respect.
    fn body_mesh() -> crate::scene::Mesh {
        let segments = 24;
        let mut vertices = Vec::new();
        for step in 0..=100 {
            let y = 1.9 * step as f32 / 100.0;
            let r = body_radius(y);
            for s in 0..segments {
                let a = s as f32 / segments as f32 * std::f32::consts::TAU;
                vertices.push(crate::scene::Vertex {
                    position: [a.cos() * r, y, a.sin() * r],
                    normal: [a.cos(), 0.0, a.sin()],
                    uv: [0.0, 0.0],
                });
            }
        }
        crate::scene::Mesh {
            name: "body".to_string(),
            vertices,
            indices: Vec::new(),
            submeshes: Vec::new(),
            skin: None,
        }
    }

    /// The radius of [`body_mesh`] at `y`, for the screen check.
    fn body_radius(y: f32) -> f32 {
        let keys = [
            (0.0f32, 0.20f32),
            (0.2, 0.16),
            (0.6, 0.22),
            (1.0, 0.30),
            (1.3, 0.28),
            (1.5, 0.34),
            (1.7, 0.13),
            (1.9, 0.12),
        ];
        for pair in keys.windows(2) {
            let (y0, r0) = pair[0];
            let (y1, r1) = pair[1];
            if y <= y1 {
                let t = ((y - y0) / (y1 - y0)).clamp(0.0, 1.0);
                return r0 + (r1 - r0) * t;
            }
        }
        keys[keys.len() - 1].1
    }

    /// The body's screen half-width at a height above its feet, in pixels: its own radius
    /// projected along the camera's right at that height.
    fn silhouette_half(
        at: [f32; 3],
        y: f32,
        radius: f32,
        view: &View,
        w: u32,
        h: u32,
    ) -> Option<f32> {
        let mid = Vec3::new(at[0], at[1], at[2] + y);
        let (ax, _) = view.project(mid, w, h)?;
        let (sx, _) = view.project(mid + view.right.scale(radius), w, h)?;
        Some((sx - ax).abs())
    }

    #[test]
    fn the_occluder_footprint_hugs_the_projected_body() {
        let heights = flat();
        let view = StdCamera::at_cell(20, 20).view(&heights);
        let (w, h) = (400u32, 300u32);
        let at = [20.0 * 1.4, 20.0 * 1.4, 0.0];
        let mesh = body_mesh();
        let solid = crate::scene::solid_of_mesh(&mesh).unwrap();
        assert!(
            solid.cx.abs() < 1e-3 && solid.cy.abs() < 1e-3,
            "the body's axis is its origin ({}, {})",
            solid.cx,
            solid.cy
        );
        let occ = Occluder::from_solid(&solid, at);
        let screen = screen_occluder(&occ, &view, w, h).unwrap();
        let mut checked = 0;
        for (i, band) in screen.bands.iter().enumerate() {
            let h0 = solid.height * crate::scene::band_fraction(i);
            let h1 = solid.height * crate::scene::band_fraction(i + 1);
            let mid = (h0 + h1) * 0.5;
            // The body's own picture at the band's mid height, projected.
            let Some(want) = silhouette_half(at, mid, body_radius(mid), &view, w, h) else {
                continue;
            };
            assert!(
                (band.half - want).abs() <= 2.0,
                "band {i} at {mid:.2}: occluder {:.1} px, body {want:.1} px",
                band.half
            );
            // ...and the band is wide enough for the whole stretch of body it stands for (the
            // body's own rings are 1.9 cm apart, so a band's lowest ring can sit that far above
            // the band's bottom edge).
            let mut y = h0;
            while y <= h1 {
                assert!(
                    solid.profile[i] + 0.02 >= body_radius(y),
                    "band {i} is narrower than the body at {y:.2} ({:.3} < {:.3})",
                    solid.profile[i],
                    body_radius(y)
                );
                y += (h1 - h0) / 8.0 + 1e-4;
            }
            checked += 1;
        }
        assert!(checked >= 8, "the bands cover the body ({checked} bands)");

        // The planted occluder a head-height wide (0.3 x the height, the rule this replaces)
        // is refused by the same check: it is wider than the body at more than one band.
        let planted = Occluder::column(at, solid.height, solid.height * 0.3);
        let planted = screen_occluder(&planted, &view, w, h).unwrap();
        let padded = planted.bands.iter().enumerate().any(|(i, band)| {
            let mid = solid.height
                * (crate::scene::band_fraction(i) + crate::scene::band_fraction(i + 1))
                * 0.5;
            silhouette_half(at, mid, body_radius(mid), &view, w, h)
                .is_some_and(|want| band.half > want + 2.0)
        });
        assert!(padded, "an occluder wider than the body is refused");
    }

    #[test]
    fn a_body_hides_the_ring_only_where_it_covers_it() {
        let heights = flat();
        let view = StdCamera::at_cell(20, 20).view(&heights);
        let (w, h) = (400u32, 300u32);
        let at = [20.0 * 1.4, 20.0 * 1.4, 0.0];
        // A figure's own ring radius: a human's is 0.5 since FIG-STAT-T9 (0.63 was the old
        // 0.35 x a head height of ~1.8).
        let ring = 0.63;
        let mesh = body_mesh();
        let solid = crate::scene::solid_of_mesh(&mesh).unwrap();
        let occ = screen_occluder(&Occluder::from_solid(&solid, at), &view, w, h).unwrap();
        let project = |x: f32, y: f32| {
            let p = Vec3::new(x, y, 0.0);
            view.project(p, w, h)
                .map(|at| (at, (p - view.eye).dot(view.forward)))
        };
        let toward =
            Vec3::new(view.forward.x, view.forward.y, 0.0).normalize_or(Vec3::new(0.0, 1.0, 0.0));
        // The part of the ring directly behind the body (the far side of the ring) is hidden.
        let behind = (at[0] + toward.x * ring, at[1] + toward.y * ring);
        if let Some((point, depth)) = project(behind.0, behind.1) {
            assert!(
                hidden_by(depth, point, &[occ]),
                "the ring behind the body is hidden"
            );
        }
        // The back arc beside the body, 60 degrees off the camera line, is beyond the ankles and
        // stays visible: that is the back arc the owner saw swallowed.
        let mut sides = Vec::new();
        for turn in [-std::f32::consts::FRAC_PI_3, std::f32::consts::FRAC_PI_3] {
            let (sin, cos) = turn.sin_cos();
            let dir = (
                toward.x * cos - toward.y * sin,
                toward.x * sin + toward.y * cos,
            );
            let x = at[0] + dir.0 * ring;
            let y = at[1] + dir.1 * ring;
            if let Some((point, depth)) = project(x, y) {
                assert!(
                    !hidden_by(depth, point, &[occ]),
                    "the back arc beside the body stays visible"
                );
                sides.push((point, depth));
            }
        }
        assert!(!sides.is_empty(), "the camera sees the ring's sides");
        // The rule this replaces made those points disappear too (a semi-circle).
        let planted = Occluder::column(at, solid.height, (solid.height * 0.3).clamp(0.3, 1.2));
        let wide = screen_occluder(&planted, &view, w, h).unwrap();
        assert!(
            sides
                .iter()
                .all(|(point, depth)| hidden_by(*depth, *point, &[wide])),
            "the head-height wide occluder swallowed the back arc"
        );
    }

    #[test]
    fn a_chest_ring_is_green_when_open_and_red_when_shut() {
        let heights = flat();
        let view = StdCamera::at_cell(20, 20).view(&heights);
        let at = [20.0 * 1.4, 20.0 * 1.4];
        let draw = |open: bool| {
            let mut out = Overlay::new(400, 300);
            Marks {
                chests: vec![ChestMark {
                    at,
                    half: 0.5,
                    height: 1.0,
                    open,
                }],
                ..Marks::default()
            }
            .draw(&view, &heights, &mut out, None);
            lit(&out)
        };
        let green = draw(true);
        assert!(green.len() > 8, "a ring has pixels");
        assert!(green.iter().all(|(_, _, p)| p[1] > p[0]));
        let red = draw(false);
        assert!(!red.is_empty());
        assert!(red.iter().all(|(_, _, p)| p[0] > p[1]));
        // A ring, not a disc: the middle stays empty.
        let middle = green
            .iter()
            .filter(|(x, y, _)| (*x as i32 - 200).abs() < 4 && (*y as i32 - 150).abs() < 4)
            .count();
        assert_eq!(middle, 0);
    }
}

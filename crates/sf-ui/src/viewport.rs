// SPDX-License-Identifier: GPL-3.0-or-later
//! The 1024x768 canvas and how it fills a window.
//!
//! Every position in the screens is a pixel of the 1024x768 reference canvas (`UI-01-02`,
//! exact): the art is authored for it and the menu code places controls with literals. At any
//! other window size the original **stretches the canvas over the whole window, each axis on
//! its own** (M-A L5, measured on a 3840x2160 screenshot pair: the menu buttons are 3.75 times
//! wider and 2.8 times taller than their canvas size, the HUD's portrait panel spans 3.75
//! times its canvas width and its top bar the full width; no letterbox bars). So the mapping
//! here has no bars: a window position `(x, y)` is canvas `(x * 1024 / w, y * 768 / h)`.
//! At 1024x768 the mapping is the identity.
//!
//! Screens that can draw at window resolution do so ([`crate::render_filling`]); the others
//! draw the canvas and [`Viewport::present`] magnifies it bilinearly.

use sf_render::hud::Surface;
use sf_render::R;

/// Reference canvas width.
pub const CANVAS_WIDTH: u32 = 1024;
/// Reference canvas height.
pub const CANVAS_HEIGHT: u32 = 768;

/// A window's pixel size and the mapping of the canvas onto it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Viewport {
    pub width: u32,
    pub height: u32,
}

impl Viewport {
    pub fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    /// Window pixels per canvas pixel on each axis, `(horizontal, vertical)`.
    pub fn scale(&self) -> (f32, f32) {
        (
            self.width as f32 / CANVAS_WIDTH as f32,
            self.height as f32 / CANVAS_HEIGHT as f32,
        )
    }

    /// The canvas rectangle inside the window: the whole window, `(0, 0, w, h)`.
    pub fn canvas_rect(&self) -> (u32, u32, u32, u32) {
        (0, 0, self.width, self.height)
    }

    /// A window position as a canvas position; `None` outside the window.
    pub fn to_canvas(&self, x: i32, y: i32) -> Option<(i32, i32)> {
        if x < 0
            || y < 0
            || i64::from(x) >= i64::from(self.width)
            || i64::from(y) >= i64::from(self.height)
        {
            return None;
        }
        let cx = i64::from(x) * i64::from(CANVAS_WIDTH) / i64::from(self.width.max(1));
        let cy = i64::from(y) * i64::from(CANVAS_HEIGHT) / i64::from(self.height.max(1));
        Some((i32::try_from(cx).ok()?, i32::try_from(cy).ok()?))
    }

    /// The canvas stretched over a window-sized surface (bilinear; at the reference size a
    /// plain copy). The canvas holds **premultiplied** pixels like every [`Surface`], so they
    /// are copied/blended as such: multiplying the coverage in again darkened every translucent
    /// canvas pixel (the menu veils and the options panel at the window sizes that stretch).
    pub fn present(&self, canvas: &Surface) -> R<Surface> {
        let mut out = Surface::new(self.width, self.height)?;
        if (self.width, self.height) == (canvas.width(), canvas.height()) {
            for y in 0..self.height {
                for x in 0..self.width {
                    if let Some(px) = canvas.pixel(x, y) {
                        out.blend_premultiplied(x, y, px);
                    }
                }
            }
            return Ok(out);
        }
        let step_x = canvas.width() as f32 / self.width as f32;
        let step_y = canvas.height() as f32 / self.height as f32;
        let (cw, ch) = (canvas.width() as usize, canvas.height() as usize);
        let stride = cw * 4;
        let src = canvas.rgba8();
        // A canvas row with nothing in it (alpha 0 throughout) adds nothing to the blend: a
        // window row that only reads such rows stays transparent and is not worked out.
        let clear_row: Vec<bool> = src
            .chunks(stride.max(4))
            .map(|row| row.as_chunks::<4>().0.iter().all(|px| px[3] == 0))
            .collect();
        // The canvas row or column a tap reads: clamped to the canvas.
        let tap = |at: f32, last: usize| (at.max(0.0) as usize).min(last);
        // Per window column: the two canvas columns it reads and the weight of the second.
        let columns: Vec<(usize, usize, f32)> = (0..self.width)
            .map(|x| {
                let fx = (x as f32 + 0.5) * step_x - 0.5;
                let x0 = fx.floor();
                (tap(x0, cw - 1), tap(x0 + 1.0, cw - 1), fx - x0)
            })
            .collect();
        let pixel_at = |row: &[u8], x: usize| -> [u8; 4] {
            row.as_chunks::<4>().0.get(x).copied().unwrap_or([0; 4])
        };
        for y in 0..self.height {
            let fy = (y as f32 + 0.5) * step_y - 0.5;
            let y0 = fy.floor();
            let ty = fy - y0;
            let (ra, rb) = (tap(y0, ch - 1), tap(y0 + 1.0, ch - 1));
            if clear_row.get(ra).copied().unwrap_or(false)
                && clear_row.get(rb).copied().unwrap_or(false)
            {
                continue;
            }
            let row_a = src.get(ra * stride..(ra + 1) * stride).unwrap_or(&[]);
            let row_b = src.get(rb * stride..(rb + 1) * stride).unwrap_or(&[]);
            for (x, &(xa, xb, tx)) in (0..self.width).zip(columns.iter()) {
                let (p00, p10) = (pixel_at(row_a, xa), pixel_at(row_a, xb));
                let (p01, p11) = (pixel_at(row_b, xa), pixel_at(row_b, xb));
                // Four equal taps give that tap back (an opaque one) or nothing (a clear one).
                if p00 == p10 && p00 == p01 && p00 == p11 {
                    match p00[3] {
                        0 => continue,
                        255 => {
                            out.blend_premultiplied(x, y, p00);
                            continue;
                        }
                        _ => {}
                    }
                }
                let corners = [
                    (p00, (1.0 - tx) * (1.0 - ty)),
                    (p10, tx * (1.0 - ty)),
                    (p01, (1.0 - tx) * ty),
                    (p11, tx * ty),
                ];
                // The canvas pixels are premultiplied: a transparent pixel adds nothing, and a
                // half-transparent one contributes half its colour and half its coverage.
                let mut acc = [0.0f32; 4];
                for (px, w) in corners {
                    acc[0] += f32::from(px[0]) * w;
                    acc[1] += f32::from(px[1]) * w;
                    acc[2] += f32::from(px[2]) * w;
                    acc[3] += f32::from(px[3]) * w;
                }
                if acc[3] <= 0.0 {
                    continue;
                }
                let q = |c: f32| c.round().clamp(0.0, 255.0) as u8;
                out.blend_premultiplied(x, y, [q(acc[0]), q(acc[1]), q(acc[2]), q(acc[3])]);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reference_size_is_the_identity() {
        let v = Viewport::new(1024, 768);
        assert_eq!(v.canvas_rect(), (0, 0, 1024, 768));
        assert_eq!(v.to_canvas(109, 140), Some((109, 140)));
        assert_eq!(v.to_canvas(1024, 5), None);
    }

    #[test]
    fn a_wider_window_stretches_each_axis_and_maps_back() {
        // 3840x2160: 3.75 per canvas column, 2.8125 per canvas row, no bars.
        let v = Viewport::new(3840, 2160);
        assert_eq!(v.scale(), (3.75, 2.8125));
        assert_eq!(v.canvas_rect(), (0, 0, 3840, 2160));
        assert_eq!(v.to_canvas(0, 0), Some((0, 0)));
        assert_eq!(v.to_canvas(3839, 2159), Some((1023, 767)));
        assert_eq!(v.to_canvas(3750, 2100), Some((1000, 746)));
        assert_eq!(v.to_canvas(3840, 10), None);
    }

    #[test]
    fn presenting_at_the_reference_size_copies_the_canvas() {
        let mut canvas = Surface::new(CANVAS_WIDTH, CANVAS_HEIGHT).unwrap();
        canvas.fill_rect(sf_render::hud::Rect::new(3, 4, 2, 2), [9, 8, 7, 255]);
        let out = Viewport::new(CANVAS_WIDTH, CANVAS_HEIGHT)
            .present(&canvas)
            .unwrap();
        assert_eq!(out, canvas);
    }

    #[test]
    fn presenting_wider_fills_the_window_and_keeps_transparency() {
        let mut canvas = Surface::new(CANVAS_WIDTH, CANVAS_HEIGHT).unwrap();
        canvas.fill_rect(
            sf_render::hud::Rect::new(0, 0, 512, 768),
            [200, 100, 50, 255],
        );
        let out = Viewport::new(2048, 768).present(&canvas).unwrap();
        assert_eq!((out.width(), out.height()), (2048, 768));
        assert_eq!(out.pixel(10, 10), Some([200, 100, 50, 255]));
        assert_eq!(out.pixel(2000, 10), Some([0, 0, 0, 0]));
    }

    #[test]
    fn presenting_keeps_a_translucent_canvas_pixels_coverage() {
        // The canvas is premultiplied: a 50% veil stays 50% through the stretch (multiplying the
        // alpha in again made the menu and options veils half as strong as the art).
        let mut canvas = Surface::new(CANVAS_WIDTH, CANVAS_HEIGHT).unwrap();
        canvas.fill_rect(sf_render::hud::Rect::new(0, 0, 512, 768), [0, 0, 0, 128]);
        let out = Viewport::new(2048, 768).present(&canvas).unwrap();
        assert_eq!(out.pixel(10, 10), Some([0, 0, 0, 128]));
        // And a half-red texel keeps its premultiplied colour.
        let mut dot = Surface::new(CANVAS_WIDTH, CANVAS_HEIGHT).unwrap();
        dot.blend(4, 4, [255, 0, 0, 128]);
        let out = Viewport::new(CANVAS_WIDTH, CANVAS_HEIGHT)
            .present(&dot)
            .unwrap();
        assert_eq!(out.pixel(4, 4), Some([128, 0, 0, 128]));
    }

    /// The stretch as it was written before the row and tap shortcuts: the reference the fast one
    /// must agree with pixel for pixel.
    fn present_reference(v: &Viewport, canvas: &Surface) -> Surface {
        let mut out = Surface::new(v.width, v.height).unwrap();
        let step_x = canvas.width() as f32 / v.width as f32;
        let step_y = canvas.height() as f32 / v.height as f32;
        for y in 0..v.height {
            let fy = (y as f32 + 0.5) * step_y - 0.5;
            let y0 = fy.floor();
            let ty = fy - y0;
            for x in 0..v.width {
                let fx = (x as f32 + 0.5) * step_x - 0.5;
                let x0 = fx.floor();
                let tx = fx - x0;
                let at = |dx: f32, dy: f32| {
                    canvas
                        .pixel((x0 + dx).max(0.0) as u32, (y0 + dy).max(0.0) as u32)
                        .or_else(|| {
                            canvas.pixel(
                                ((x0 + dx).max(0.0) as u32).min(canvas.width() - 1),
                                ((y0 + dy).max(0.0) as u32).min(canvas.height() - 1),
                            )
                        })
                        .unwrap_or([0; 4])
                };
                let corners = [
                    (at(0.0, 0.0), (1.0 - tx) * (1.0 - ty)),
                    (at(1.0, 0.0), tx * (1.0 - ty)),
                    (at(0.0, 1.0), (1.0 - tx) * ty),
                    (at(1.0, 1.0), tx * ty),
                ];
                // Premultiplied blend, so a transparent canvas pixel adds no colour.
                let mut acc = [0.0f32; 4];
                for (px, w) in corners {
                    for (c, slot) in acc.iter_mut().enumerate().take(4) {
                        *slot += f32::from(px[c]) * w;
                    }
                }
                if acc[3] <= 0.0 {
                    continue;
                }
                let q = |c: f32| c.round().clamp(0.0, 255.0) as u8;
                out.blend_premultiplied(x, y, [q(acc[0]), q(acc[1]), q(acc[2]), q(acc[3])]);
            }
        }
        out
    }

    #[test]
    fn the_fast_stretch_is_the_reference_stretch() {
        // A canvas with opaque, translucent and clear areas, edges and noise.
        let mut canvas = Surface::new(CANVAS_WIDTH, CANVAS_HEIGHT).unwrap();
        canvas.fill_rect(
            sf_render::hud::Rect::new(0, 0, CANVAS_WIDTH, 33),
            [0, 0, 0, 255],
        );
        canvas.fill_rect(
            sf_render::hud::Rect::new(0, 645, CANVAS_WIDTH, 123),
            [0, 0, 0, 255],
        );
        canvas.fill_rect(
            sf_render::hud::Rect::new(100, 200, 300, 200),
            [200, 90, 30, 128],
        );
        let mut seed = 12345u32;
        for _ in 0..4000 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let (x, y) = ((seed >> 8) % CANVAS_WIDTH, (seed >> 20) % CANVAS_HEIGHT);
            canvas.blend(x, y, [(seed & 255) as u8, 77, 190, (seed >> 4 & 255) as u8]);
        }
        for (w, h) in [
            (2048, 768),
            (1280, 720),
            (1920, 1080),
            (640, 400),
            (3000, 1700),
        ] {
            let v = Viewport::new(w, h);
            assert_eq!(
                v.present(&canvas).unwrap(),
                present_reference(&v, &canvas),
                "{w}x{h}"
            );
        }
    }
}

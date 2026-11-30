// SPDX-License-Identifier: GPL-3.0-or-later
//! A small RGBA canvas for the lane's diagnostic pictures (viseme timelines, landmark charts),
//! written as PNG. Tooling only: nothing in the game draws through it.

use sf_core::error::{Error, ErrorKind, R};

/// An RGBA8 picture with clipped drawing primitives.
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// An RGBA colour.
pub type Rgba = [u8; 4];

impl Canvas {
    /// A canvas filled with `background`.
    pub fn new(width: u32, height: u32, background: Rgba) -> Self {
        let n = (width as usize) * (height as usize);
        let mut pixels = Vec::with_capacity(n * 4);
        for _ in 0..n {
            pixels.extend_from_slice(&background);
        }
        Self {
            width,
            height,
            pixels,
        }
    }

    /// Wrap existing RGBA8 pixels; `None` when the length does not match.
    pub fn from_rgba(width: u32, height: u32, pixels: Vec<u8>) -> Option<Self> {
        (pixels.len() == (width as usize) * (height as usize) * 4).then_some(Self {
            width,
            height,
            pixels,
        })
    }

    /// Blend one pixel (alpha from `c[3]`); outside the canvas is ignored.
    pub fn put(&mut self, x: i32, y: i32, c: Rgba) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let i = ((y as usize) * (self.width as usize) + x as usize) * 4;
        if let Some([r, g, b, alpha]) = self.pixels.get_mut(i..i + 4) {
            let a = u32::from(c[3]);
            for (dst, src) in [r, g, b].into_iter().zip(c) {
                *dst = ((u32::from(src) * a + u32::from(*dst) * (255 - a)) / 255) as u8;
            }
            *alpha = 255;
        }
    }

    /// A filled axis-aligned rectangle.
    pub fn rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: Rgba) {
        for y in y0.min(y1)..=y0.max(y1) {
            for x in x0.min(x1)..=x0.max(x1) {
                self.put(x, y, c);
            }
        }
    }

    /// A one-pixel line (DDA).
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Rgba) {
        let steps = (x1 - x0).abs().max((y1 - y0).abs()).ceil().max(1.0) as i32;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            self.put(
                (x0 + (x1 - x0) * t).round() as i32,
                (y0 + (y1 - y0) * t).round() as i32,
                c,
            );
        }
    }

    /// A filled square dot of half-size `r`.
    pub fn dot(&mut self, x: f32, y: f32, r: i32, c: Rgba) {
        let (cx, cy) = (x.round() as i32, y.round() as i32);
        self.rect(cx - r, cy - r, cx + r, cy + r, c);
    }

    /// Text in the built-in 3x5 font, `scale` pixels per font pixel. Unknown glyphs are blank.
    pub fn text(&mut self, x: i32, y: i32, scale: i32, s: &str, c: Rgba) {
        let mut pen = x;
        for ch in s.chars() {
            let rows = glyph(ch.to_ascii_uppercase());
            for (ry, row) in rows.iter().enumerate() {
                for rx in 0..3 {
                    if row & (0b100 >> rx) != 0 {
                        let px = pen + rx * scale;
                        let py = y + ry as i32 * scale;
                        self.rect(px, py, px + scale - 1, py + scale - 1, c);
                    }
                }
            }
            pen += 4 * scale;
        }
    }

    /// Encode as PNG.
    pub fn to_png(&self) -> R<Vec<u8>> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, self.width, self.height);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc
                .write_header()
                .map_err(|e| Error::new(ErrorKind::Io).context(format!("png header: {e}")))?;
            w.write_image_data(&self.pixels)
                .map_err(|e| Error::new(ErrorKind::Io).context(format!("png data: {e}")))?;
        }
        Ok(out)
    }
}

/// The 3x5 font: five rows, the low three bits of each, MSB = left column.
fn glyph(c: char) -> [u8; 5] {
    match c {
        '0' => [7, 5, 5, 5, 7],
        '1' => [2, 6, 2, 2, 7],
        '2' => [7, 1, 7, 4, 7],
        '3' => [7, 1, 3, 1, 7],
        '4' => [5, 5, 7, 1, 1],
        '5' => [7, 4, 7, 1, 7],
        '6' => [7, 4, 7, 5, 7],
        '7' => [7, 1, 1, 2, 2],
        '8' => [7, 5, 7, 5, 7],
        '9' => [7, 5, 7, 1, 7],
        'A' => [2, 5, 7, 5, 5],
        'B' => [6, 5, 6, 5, 6],
        'C' => [3, 4, 4, 4, 3],
        'D' => [6, 5, 5, 5, 6],
        'E' => [7, 4, 6, 4, 7],
        'F' => [7, 4, 6, 4, 4],
        'G' => [3, 4, 5, 5, 3],
        'H' => [5, 5, 7, 5, 5],
        'I' => [7, 2, 2, 2, 7],
        'J' => [1, 1, 1, 5, 2],
        'K' => [5, 5, 6, 5, 5],
        'L' => [4, 4, 4, 4, 7],
        'M' => [5, 7, 7, 5, 5],
        'N' => [6, 5, 5, 5, 5],
        'O' => [2, 5, 5, 5, 2],
        'P' => [6, 5, 6, 4, 4],
        'Q' => [2, 5, 5, 6, 3],
        'R' => [6, 5, 6, 5, 5],
        'S' => [3, 4, 2, 1, 6],
        'T' => [7, 2, 2, 2, 2],
        'U' => [5, 5, 5, 5, 7],
        'V' => [5, 5, 5, 5, 2],
        'W' => [5, 5, 7, 7, 5],
        'X' => [5, 5, 2, 5, 5],
        'Y' => [5, 5, 2, 2, 2],
        'Z' => [7, 1, 2, 4, 7],
        '.' => [0, 0, 0, 0, 2],
        ',' => [0, 0, 0, 2, 4],
        ':' => [0, 2, 0, 2, 0],
        '-' => [0, 0, 7, 0, 0],
        '_' => [0, 0, 0, 0, 7],
        '/' => [1, 1, 2, 4, 4],
        '(' => [1, 2, 2, 2, 1],
        ')' => [4, 2, 2, 2, 4],
        '=' => [0, 7, 0, 7, 0],
        '%' => [5, 1, 2, 4, 5],
        '\'' => [2, 2, 0, 0, 0],
        '?' => [7, 1, 2, 0, 2],
        '!' => [2, 2, 2, 0, 2],
        _ => [0; 5],
    }
}

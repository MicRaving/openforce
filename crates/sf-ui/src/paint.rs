// SPDX-License-Identifier: GPL-3.0-or-later
//! A painter that draws a 1024x768 layout onto a surface of any size.
//!
//! The windows (character window, its pages) are laid out in canvas pixels and drawn with a
//! [`Paint`]: skins and rectangles are stretched per axis (`UI-01-02`), text is **not**
//! stretched: glyphs come from the face the engine picks for the surface's height
//! ([`crate::text::face_stem`]) and are placed at the scaled position. Measuring (wrapping,
//! line height, how many rows fit) is done in canvas units with the faces of the canvas height,
//! so a layout does not change with the window size.

use sf_render::hud::{Rect, Surface};

use crate::hud::Area;
use crate::skin::{Skin, SkinCache, UiScale};
use crate::text::FontSet;

/// How a text sits on its x position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Centre,
    Right,
}

/// A surface with the stretch from the canvas and the two face sets.
pub struct Paint<'a> {
    pub surface: &'a mut Surface,
    pub scale: UiScale,
    /// Faces of the canvas height: measure with these.
    pub layout: &'a FontSet,
    /// Faces of the surface height: draw with these.
    pub glyphs: &'a FontSet,
    /// Kept samples of the big skins (the in-game menu's dialog), when the caller has some.
    pub skin_cache: Option<&'a SkinCache>,
}

impl<'a> Paint<'a> {
    /// A painter for a canvas-sized surface: one set of faces, no stretch.
    pub fn canvas(surface: &'a mut Surface, fonts: &'a FontSet) -> Paint<'a> {
        Paint {
            surface,
            scale: UiScale::IDENTITY,
            layout: fonts,
            glyphs: fonts,
            skin_cache: None,
        }
    }

    /// A painter for a window-sized surface.
    pub fn filling(
        surface: &'a mut Surface,
        layout: &'a FontSet,
        glyphs: &'a FontSet,
    ) -> Paint<'a> {
        let scale = UiScale::filling(surface.width(), surface.height());
        Paint {
            surface,
            scale,
            layout,
            glyphs,
            skin_cache: None,
        }
    }

    /// The same painter with the big skins' samples kept in cache (menuperf-r59).
    pub fn with_skin_cache(mut self, cache: &'a SkinCache) -> Paint<'a> {
        self.skin_cache = Some(cache);
        self
    }

    /// Draw a skin with its origin at a canvas position. Returns the texels written.
    pub fn skin(&mut self, skin: &Skin, x: i32, y: i32) -> u64 {
        self.skin_veiled(skin, x, y, 255)
    }

    /// Draw a skin translucent.
    pub fn skin_veiled(&mut self, skin: &Skin, x: i32, y: i32, opacity: u8) -> u64 {
        match self.skin_cache {
            Some(cache) => skin.draw_scaled_cached(self.surface, x, y, opacity, self.scale, cache),
            None => skin.draw_scaled(self.surface, x, y, opacity, self.scale),
        }
    }

    /// Draw a skin stretched over a canvas rectangle. Returns the texels written.
    pub fn skin_in(&mut self, skin: &Skin, area: Area) -> u64 {
        let r = self.surface_rect(area);
        let rect = (
            r.x,
            r.y,
            i32::try_from(r.w).unwrap_or(0),
            i32::try_from(r.h).unwrap_or(0),
        );
        match self.skin_cache {
            Some(cache) => skin.draw_into_cached(self.surface, rect, cache),
            None => skin.draw_into(self.surface, rect.0, rect.1, rect.2, rect.3),
        }
    }

    /// [`Paint::skin_in`] with every texel's colour multiplied by `tint` (the blocked picture of
    /// `UI-01-121`; the cached sample is only reused at the picture's own colour).
    pub fn skin_in_tinted(&mut self, skin: &Skin, area: Area, tint: [u8; 3]) -> u64 {
        if tint == [255; 3] {
            return self.skin_in(skin, area);
        }
        let r = self.surface_rect(area);
        skin.draw_into_tinted(
            self.surface,
            (
                r.x,
                r.y,
                i32::try_from(r.w).unwrap_or(0),
                i32::try_from(r.h).unwrap_or(0),
            ),
            255,
            tint,
        )
    }

    /// A canvas rectangle in surface pixels.
    pub fn surface_rect(&self, area: Area) -> Rect {
        let x0 = self.scale.x(area.0);
        let y0 = self.scale.y(area.1);
        let x1 = self
            .scale
            .x(area.0.saturating_add(i32::try_from(area.2).unwrap_or(0)));
        let y1 = self
            .scale
            .y(area.1.saturating_add(i32::try_from(area.3).unwrap_or(0)));
        Rect::new(
            x0,
            y0,
            u32::try_from((x1 - x0).max(0)).unwrap_or(0),
            u32::try_from((y1 - y0).max(0)).unwrap_or(0),
        )
    }

    /// Draw into a canvas rectangle through a shape mask (UI-01-78): `draw` gets a transparent
    /// scratch surface the size of the rectangle in surface pixels (origin 0, 0) and only the
    /// part the mask covers is laid over the surface.
    pub fn masked(
        &mut self,
        mask: &crate::skin::AlphaMask,
        area: Area,
        draw: &dyn Fn(&mut Surface, u32, u32),
    ) {
        let r = self.surface_rect(area);
        let (w, h) = (r.w, r.h);
        mask.paint(
            self.surface,
            (
                r.x,
                r.y,
                i32::try_from(w).unwrap_or(0),
                i32::try_from(h).unwrap_or(0),
            ),
            &|scratch| draw(scratch, w, h),
        );
    }

    /// As [`Paint::masked`] without a mask (the art was not found): the drawing goes straight on.
    pub fn masked_plain(&mut self, area: Area, draw: &dyn Fn(&mut Surface, u32, u32)) {
        let r = self.surface_rect(area);
        let Ok(mut scratch) = Surface::new(r.w.max(1), r.h.max(1)) else {
            return;
        };
        draw(&mut scratch, r.w, r.h);
        crate::hud::blit(self.surface, &scratch, r.x, r.y);
    }

    /// Fill (blend) a canvas rectangle.
    pub fn fill(&mut self, area: Area, colour: [u8; 4]) {
        let r = self.surface_rect(area);
        self.surface.fill_rect(r, colour);
    }

    /// Draw a picture (a premultiplied surface, e.g. a bust) scaled into a canvas rectangle,
    /// nearest-sampled. Used for the monument queue's hero portrait.
    pub fn surface_in(&mut self, picture: &Surface, area: Area) {
        let r = self.surface_rect(area);
        let (pw, ph) = (picture.width(), picture.height());
        if pw == 0 || ph == 0 || r.w == 0 || r.h == 0 {
            return;
        }
        let (x0, y0, x1, y1) = self.surface.draw_bounds();
        for row in r.y.max(y0)..r.y.saturating_add(r.h as i32).min(y1) {
            let ty = u32::try_from(
                (i64::from(row - r.y) * i64::from(ph) / i64::from(r.h.max(1))).max(0),
            )
            .unwrap_or(0)
            .min(ph - 1);
            for col in r.x.max(x0)..r.x.saturating_add(r.w as i32).min(x1) {
                let tx = u32::try_from(
                    (i64::from(col - r.x) * i64::from(pw) / i64::from(r.w.max(1))).max(0),
                )
                .unwrap_or(0)
                .min(pw - 1);
                let Some(px) = picture.pixel(tx, ty) else {
                    continue;
                };
                if px[3] == 0 {
                    continue;
                }
                if let (Ok(sx), Ok(sy)) = (u32::try_from(col), u32::try_from(row)) {
                    self.surface.blend_premultiplied(sx, sy, px);
                }
            }
        }
    }

    /// The line height of `font` in canvas pixels (0 for a face that is not loaded).
    pub fn line_height(&self, font: u8) -> i32 {
        self.layout
            .get(font)
            .map_or(0, |f| i32::from(f.table().line_height()))
    }

    /// The width of `text` in canvas pixels.
    pub fn text_width(&self, font: u8, text: &str) -> u32 {
        self.layout.get(font).map_or(0, |f| f.text_width(text))
    }

    /// The width `text` is drawn at, in **surface** pixels (the glyph face's own advance, which
    /// [`Paint::text`] aligns by). [`Paint::text_width`] is the layout face's width: canvas
    /// pixels, or surface pixels when the layout face is the glyph face - not one unit, so a
    /// caller that places a second string after a first uses this one (r64: the load screen's
    /// info values sat on their labels at every window size but 1024 wide).
    pub fn text_surface_width(&self, font: u8, text: &str) -> u32 {
        self.glyphs.get(font).map_or(0, |f| f.text_width(text))
    }

    /// Draw `text` with its top at canvas `y` and placed on canvas `x` by `align`.
    pub fn text(
        &mut self,
        font: u8,
        x: i32,
        y: i32,
        text: &str,
        colour: [u8; 3],
        align: TextAlign,
    ) {
        let Some(face) = self.glyphs.get(font) else {
            return;
        };
        let width = i32::try_from(face.text_width(text)).unwrap_or(0);
        let left = match align {
            TextAlign::Left => self.scale.x(x),
            TextAlign::Centre => self.scale.x(x) - width / 2,
            TextAlign::Right => self.scale.x(x) - width,
        };
        // The line is centred in the canvas line the layout face measures.
        let layout_line = self.line_height(font);
        let glyph_line = i32::from(face.table().line_height());
        // A layout face the size of the glyph face is the glyph face itself (the native-resolution
        // path of one face set): its line height is already in surface pixels, and scaling it again
        // dropped the text a row below its bar at 4K (item 51).
        let top = if layout_line == glyph_line {
            self.scale.y(y)
        } else {
            self.scale.y(y) + (self.scale.y(layout_line) - glyph_line) / 2
        };
        face.draw_text_tinted(self.surface, left, top, text, colour);
    }
}

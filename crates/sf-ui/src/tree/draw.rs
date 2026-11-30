// SPDX-License-Identifier: GPL-3.0-or-later
//! Drawing (UI-TREE-05): per node exactly the calls `Screen::draw_scaled` makes for the same
//! widget kind, so the pixels are the legacy ones; the CPU rasteriser and its caches are untouched.

use sf_render::hud::{Rect, Surface};

use super::{wrap_lines, Kind, Tree, Wrap, ROOT};
use crate::skin::UiScale;
use crate::text::FontSet;
use crate::widget::{draw_caption, rect_span, Align, ButtonState, DrawReport};

impl<A: Copy> Tree<A> {
    /// Draw every visible node onto a canvas-sized surface.
    pub fn draw(&self, surface: &mut Surface, fonts: &FontSet) -> DrawReport {
        self.draw_scaled(surface, fonts, UiScale::IDENTITY)
    }

    /// Draw every visible node onto a surface the canvas is stretched to fill (UI-01-02).
    pub fn draw_scaled(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
    ) -> DrawReport {
        self.draw_filtered(surface, fonts, scale, None)
    }

    /// [`Tree::draw_scaled`] for a surface clipped to the canvas rectangle `within`: nodes whose
    /// cached area cannot reach it are skipped (a node never measured is drawn).
    pub fn draw_within(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        within: Rect,
    ) -> DrawReport {
        self.draw_filtered(surface, fonts, scale, Some(within))
    }

    /// Repaint the canvas rectangles `rects` in a kept picture of the whole screen: each one, in
    /// window pixels grown by two, is cleared to `clear` and drawn again under that clip (the
    /// shell's `repaint_rects` rule), which leaves exactly what a whole draw would.
    pub fn repaint(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        rects: &[Rect],
        clear: [u8; 4],
    ) -> DrawReport {
        self.repaint_over(surface, fonts, scale, rects, clear, &|_, _, _, _| {})
    }

    /// [`Tree::repaint`] for a screen with a [`super::Overlay`] drawn over its nodes (a `Paint`
    /// painter of the shell: the saved-games list, a question box): under each rectangle's clip the
    /// nodes are drawn again and the overlay after them, which is what a whole draw leaves.
    pub fn repaint_over(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        rects: &[Rect],
        clear: [u8; 4],
        overlay: &super::Overlay,
    ) -> DrawReport {
        let mut report = DrawReport::default();
        for r in rects {
            let w = i32::try_from(r.w).unwrap_or(0);
            let h = i32::try_from(r.h).unwrap_or(0);
            let (x0, y0) = (scale.x(r.x) - 2, scale.y(r.y) - 2);
            let (x1, y1) = (scale.x(r.x + w) + 2, scale.y(r.y + h) + 2);
            let clip = Rect::new(
                x0,
                y0,
                u32::try_from(x1 - x0).unwrap_or(0),
                u32::try_from(y1 - y0).unwrap_or(0),
            );
            surface.set_clip(Some(clip));
            if clear == [0; 4] {
                // A layer over another picture: `fill_rect` would blend nothing over what is
                // there, so the rectangle is made transparent again.
                surface.clear_rect(clip);
            } else {
                surface.fill_rect(clip, clear);
            }
            let grow = (2.0 / scale.sx.min(scale.sy).max(0.01)).ceil() as i32 + 1;
            let grow_u = u32::try_from(2 * grow).unwrap_or(0);
            let within = Rect::new(
                r.x - grow,
                r.y - grow,
                r.w.saturating_add(grow_u),
                r.h.saturating_add(grow_u),
            );
            let one = self.draw_within(surface, fonts, scale, within);
            overlay(surface, fonts, scale, Some(within));
            report.skin_texels += one.skin_texels;
            report.glyph_texels += one.glyph_texels;
            for f in one.missing_faces {
                if !report.missing_faces.contains(&f) {
                    report.missing_faces.push(f);
                }
            }
        }
        surface.set_clip(None);
        report
    }

    fn draw_filtered(
        &self,
        surface: &mut Surface,
        fonts: &FontSet,
        scale: UiScale,
        within: Option<Rect>,
    ) -> DrawReport {
        let mut report = DrawReport::default();
        let reach = within.map(rect_span);
        let measured = self.area_key.is_some() && !self.full;
        // The clip the caller set, restored after a clipping panel's subtree.
        let outer = surface.draw_bounds();
        for id in &self.order {
            if *id == ROOT {
                continue;
            }
            let Some(n) = self.node(*id) else { continue };
            if !n.visible {
                continue;
            }
            if let (Some((wx0, wx1, wy0, wy1)), true, Some(area)) = (reach, measured, n.area) {
                let (x0, x1, y0, y1) = rect_span(area);
                if !(x0 < wx1 && wx0 < x1 && y0 < wy1 && wy0 < y1) {
                    continue;
                }
            }
            if let Some(clip) = n.clip {
                set_window_clip(surface, outer, clip, scale);
            }
            let abs = n.abs;
            match &n.kind {
                Kind::Panel { .. } => {}
                Kind::Image(skin) => {
                    report.skin_texels += skin.draw_scaled(surface, abs.x, abs.y, n.opacity, scale);
                }
                Kind::Stretched(skin) => {
                    let w = i32::try_from(abs.w).unwrap_or(0);
                    let h = i32::try_from(abs.h).unwrap_or(0);
                    let (x0, y0) = (scale.x(abs.x), scale.y(abs.y));
                    let (x1, y1) = (
                        scale.x(abs.x.saturating_add(w)),
                        scale.y(abs.y.saturating_add(h)),
                    );
                    report.skin_texels += skin.draw_into_tinted(
                        surface,
                        (x0, y0, x1 - x0, y1 - y0),
                        n.opacity,
                        [255; 3],
                    );
                }
                Kind::Text(c) => draw_caption(
                    surface,
                    fonts,
                    &mut report,
                    abs,
                    scale,
                    &c.text,
                    c.font,
                    c.align,
                    c.colour,
                ),
                Kind::Button { skins, caption } => {
                    let skin = match self.button_state(*id) {
                        ButtonState::Normal => &skins.normal,
                        ButtonState::Hover => skins.hover.as_ref().unwrap_or(&skins.normal),
                        ButtonState::Pressed => &skins.pressed,
                        ButtonState::Disabled => &skins.disabled,
                    };
                    report.skin_texels += skin.draw_scaled(surface, abs.x, abs.y, 255, scale);
                    draw_caption(
                        surface,
                        fonts,
                        &mut report,
                        abs,
                        scale,
                        &caption.text,
                        caption.font,
                        Align::Centre,
                        caption.colour,
                    );
                }
                Kind::Custom(custom) => {
                    report.skin_texels += custom.draw(surface, abs, scale);
                }
                Kind::Paragraph { caption, wrap } => {
                    for (i, line) in wrap_lines(&caption.text, *wrap).iter().enumerate() {
                        draw_caption(
                            surface,
                            fonts,
                            &mut report,
                            line_rect(abs, *wrap, i),
                            scale,
                            line,
                            caption.font,
                            caption.align,
                            caption.colour,
                        );
                    }
                }
            }
            if n.clip.is_some() {
                restore_clip(surface, outer);
            }
        }
        report
    }
}

/// The rectangle of line `i` of a paragraph whose block is `block`.
pub(super) fn line_rect(block: Rect, wrap: Wrap, i: usize) -> Rect {
    let step = i32::try_from(i)
        .unwrap_or(i32::MAX)
        .saturating_mul(i32::try_from(wrap.line_h).unwrap_or(0));
    Rect::new(block.x, block.y.saturating_add(step), block.w, wrap.line_h)
}

/// Clip the surface to the canvas rectangle `clip` (in window pixels) inside the caller's bounds.
fn set_window_clip(surface: &mut Surface, outer: (i32, i32, i32, i32), clip: Rect, scale: UiScale) {
    let w = i32::try_from(clip.w).unwrap_or(0);
    let h = i32::try_from(clip.h).unwrap_or(0);
    let x0 = scale.x(clip.x).max(outer.0);
    let y0 = scale.y(clip.y).max(outer.1);
    let x1 = scale.x(clip.x.saturating_add(w)).min(outer.2);
    let y1 = scale.y(clip.y.saturating_add(h)).min(outer.3);
    surface.set_clip(Some(Rect::new(
        x0,
        y0,
        u32::try_from(x1.saturating_sub(x0)).unwrap_or(0),
        u32::try_from(y1.saturating_sub(y0)).unwrap_or(0),
    )));
}

/// Put back the caller's bounds (`None` when they were the whole surface).
fn restore_clip(surface: &mut Surface, outer: (i32, i32, i32, i32)) {
    let whole = (
        0,
        0,
        i32::try_from(surface.width()).unwrap_or(i32::MAX),
        i32::try_from(surface.height()).unwrap_or(i32::MAX),
    );
    if outer == whole {
        surface.set_clip(None);
    } else {
        surface.set_clip(Some(Rect::new(
            outer.0,
            outer.1,
            u32::try_from(outer.2.saturating_sub(outer.0)).unwrap_or(0),
            u32::try_from(outer.3.saturating_sub(outer.1)).unwrap_or(0),
        )));
    }
}

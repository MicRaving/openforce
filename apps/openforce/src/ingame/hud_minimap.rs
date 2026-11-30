// SPDX-License-Identifier: GPL-3.0-or-later
//! The minimap on its own layer (PERF-01, r42). The dots, the view mark and the alert rings move
//! with the game; the terrain, the fog and the day's veil under them do not. The minimap's zone
//! keeps a base picture (the backdrop, the panels and the static terrain, painted without the
//! moving parts), and a frame where only the map changed paints the zone alone: the base, the
//! moving parts, the RTS panel, then the tooltip and the cursor, in the order the full paint draws
//! them in. Anything else over the zone (a window, a menu, a dialog, the trade or travel layer)
//! keeps the ordinary replay of the zone.

use super::hud_cache::PaintCtx;
use super::*;

/// What the static base was painted from: the viewport, the dialog mode, the fog's revision, the
/// day's fraction (the veil) and the map picture's revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MinimapBaseKey {
    viewport: (u32, u32),
    dialog: bool,
    fog: u64,
    day: u16,
    picture: u64,
}

/// The HUD picture without the minimap's moving parts and without what is drawn over the zone.
/// Only the minimap's zone of it is read.
pub(super) struct MinimapBase {
    pub(super) key: MinimapBaseKey,
    surface: Surface,
}

/// Whether two non-empty rectangles share a pixel.
pub(super) fn overlaps(a: Rect, b: Rect) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let (ax1, ay1) = (
        i64::from(a.x) + i64::from(a.w),
        i64::from(a.y) + i64::from(a.h),
    );
    let (bx1, by1) = (
        i64::from(b.x) + i64::from(b.w),
        i64::from(b.y) + i64::from(b.h),
    );
    i64::from(a.x) < bx1 && i64::from(b.x) < ax1 && i64::from(a.y) < by1 && i64::from(b.y) < ay1
}

/// The parts of `p` outside `r`: up to four rectangles, none when `r` covers `p`.
pub(super) fn minus(p: Rect, r: Rect) -> Vec<Rect> {
    if !overlaps(p, r) {
        return vec![p];
    }
    let (px0, py0) = (i64::from(p.x), i64::from(p.y));
    let (px1, py1) = (px0 + i64::from(p.w), py0 + i64::from(p.h));
    let (rx0, ry0) = (i64::from(r.x), i64::from(r.y));
    let (rx1, ry1) = (rx0 + i64::from(r.w), ry0 + i64::from(r.h));
    let piece = |x0: i64, y0: i64, x1: i64, y1: i64| -> Option<Rect> {
        (x1 > x0 && y1 > y0)
            .then(|| Rect::new(x0 as i32, y0 as i32, (x1 - x0) as u32, (y1 - y0) as u32))
    };
    // The band of `r`'s rows, clamped to `p`, and the parts above and below it.
    let (cy0, cy1) = (ry0.clamp(py0, py1), ry1.clamp(py0, py1));
    let (cx0, cx1) = (rx0.clamp(px0, px1), rx1.clamp(px0, px1));
    let mut out = Vec::new();
    out.extend(piece(px0, py0, px1, cy0));
    out.extend(piece(px0, cy1, px1, py1));
    out.extend(piece(px0, cy0, cx0, cy1));
    out.extend(piece(cx1, cy0, px1, cy1));
    out
}

/// The smallest rectangle holding both (perf-r48).
pub(super) fn union(a: Rect, b: Rect) -> Rect {
    let (ax0, ay0) = (i64::from(a.x), i64::from(a.y));
    let (ax1, ay1) = (ax0 + i64::from(a.w), ay0 + i64::from(a.h));
    let (bx0, by0) = (i64::from(b.x), i64::from(b.y));
    let (bx1, by1) = (bx0 + i64::from(b.w), by0 + i64::from(b.h));
    let (x0, y0, x1, y1) = (ax0.min(bx0), ay0.min(by0), ax1.max(bx1), ay1.max(by1));
    Rect::new(
        x0 as i32,
        y0 as i32,
        u32::try_from(x1 - x0).unwrap_or(0),
        u32::try_from(y1 - y0).unwrap_or(0),
    )
}

/// The minimap zone's repaint clip (perf-r48): the whole `zone`, unless the only thing that moved
/// is the camera's view mark, no pointer box waits on the zone, and the last mark box is known -
/// then the union of the mark's old and new boxes, which repaints (and erases) exactly the mark.
/// A `None` previous box - the zone was repainted outside this path (a full replay, a new zone) -
/// means the whole zone: a stale box could leave the mark's last pixels the union does not cover.
pub(super) fn mark_clip(
    zone: Rect,
    fast_map: bool,
    pointer_quiet: bool,
    only_mark_moved: bool,
    before: Option<Rect>,
    now: Option<Rect>,
) -> Rect {
    match (fast_map, pointer_quiet, only_mark_moved, before) {
        (true, true, true, Some(before)) => union(before, now.unwrap_or(before)),
        _ => zone,
    }
}

impl GameUi {
    /// The box the minimap's view mark covers for `state`, in surface pixels (perf-r48): the
    /// rectangle the mark is drawn in is the minimap window's, not the grown zone a repaint is
    /// clipped to ([`Hud::minimap_mark_box`]).
    pub(super) fn minimap_mark_box(&self, scale: UiScale, state: &HudState) -> Option<Rect> {
        self.hud.minimap_mark_box(scale, state.camera?)
    }
    /// Whether something is drawn over the minimap's zone that the base does not hold: a dialog,
    /// the inventory, the loot, the trade or travel window, or the game menu.
    pub(super) fn minimap_overlaid(&self) -> bool {
        self.hud.dialog_mode()
            || self.inventory_open
            || self.loot_open()
            || self.trade_overlays_hud()
            || self.travel.is_open()
            || self.menu_open()
    }

    /// The base key for the picture now.
    pub(super) fn minimap_key(&self, viewport: (u32, u32), state: &HudState) -> MinimapBaseKey {
        MinimapBaseKey {
            viewport,
            dialog: self.hud.dialog_mode(),
            fog: self.fog_rev,
            day: state.day_fraction,
            picture: self.hud.minimap_rev(),
        }
    }

    /// The static base of the zone, painted from the current state without the minimap's moving
    /// parts (no dots, alerts or view mark) and without the RTS panel, the tooltip and the cursor,
    /// which are painted over it.
    pub(super) fn minimap_base(
        &self,
        key: MinimapBaseKey,
        zone: Rect,
        fonts: &FontSet,
        scale: UiScale,
        scene: &HudScene<'_>,
        ctx: &PaintCtx<'_>,
    ) -> Option<MinimapBase> {
        let (w, h) = key.viewport;
        let mut surface = Surface::new(w, h).ok()?;
        surface.set_clip(Some(zone));
        let mut clean = ctx.state.clone();
        clean.dots.clear();
        clean.alerts.clear();
        clean.camera = None;
        match self
            .backdrops
            .iter()
            .find(|b| b.size == key.viewport && b.dialog == key.dialog)
        {
            Some(b) => surface.copy_from(&b.surface),
            None => {
                self.hud.draw_backgrounds(&mut surface, scale);
            }
        }
        self.hud
            .draw_foreground(&mut surface, fonts, scale, &clean, scene);
        surface.set_clip(None);
        Some(MinimapBase { key, surface })
    }

    /// The zone painted over its base: the moving parts, then the RTS panel, the tooltip and the
    /// cursor (the order of [`GameUi::paint`]). Returns the tooltip's box. `clip` is the part of
    /// the zone to repaint: the whole zone, or - when the only thing that moved is the camera's
    /// view mark - the union of the mark's old and new boxes (perf-r48).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_minimap_zone(
        &self,
        surface: &mut Surface,
        base: &MinimapBase,
        clip: Rect,
        fonts: &FontSet,
        scale: UiScale,
        scene: &HudScene<'_>,
        ctx: &PaintCtx<'_>,
    ) -> Option<Rect> {
        surface.set_clip(Some(clip));
        surface.clear_rect(clip);
        surface.copy_from(&base.surface);
        self.hud
            .draw_minimap_dynamic(surface, scale, ctx.state, scene);
        {
            let mut paint = sf_ui::Paint::filling(surface, &self.fonts, fonts);
            self.draw_rts(&mut paint);
        }
        let tip = self.draw_tooltip(surface, fonts, scale, ctx);
        self.draw_cursor(surface, scale);
        surface.set_clip(None);
        tip
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Damage from setters (UI-TREE-04): a changed node gives its old area at once and its new area
//! when the damage is taken. Areas are measured once per change, never per frame.

use sf_render::hud::Rect;

use super::{intersect, wrap_lines, Kind, Node, NodeId, Tree};
use crate::skin::{Skin, UiScale};
use crate::text::FontSet;
use crate::widget::{
    caption_span, rect_span, span_rect, union_span, Align, PARTIAL_LIMIT_PERCENT, SKIN_SLACK,
};

impl<A: Copy> Tree<A> {
    /// Record `id`'s change: its old area (if it was visible) is damage now, its new one later.
    pub(super) fn mark(&mut self, id: NodeId) {
        if self.full {
            return;
        }
        let Some(n) = self.nodes.get_mut(id.index()).filter(|n| n.alive) else {
            return;
        };
        if n.queued {
            return;
        }
        if n.visible {
            match n.area {
                Some(area) => self.damage.push(area),
                // Never measured: nothing is known about where it was drawn.
                None => {
                    self.full = true;
                    return;
                }
            }
        }
        n.queued = true;
        self.queued.push(id);
    }

    /// [`Tree::mark`] for `id` and every node below it.
    pub(super) fn mark_subtree(&mut self, id: NodeId) {
        for at in self.subtree(id) {
            self.mark(at);
        }
    }

    /// Queue the new areas of `id`'s subtree (after a move or a visibility change) without old
    /// damage (the marks before the change recorded that).
    pub(super) fn requeue_subtree(&mut self, id: NodeId) {
        for at in self.subtree(id) {
            self.queue_new(at);
        }
    }

    /// Queue a node whose new area is damage and whose old one is not (a node just added).
    pub(super) fn queue_new(&mut self, id: NodeId) {
        if self.full {
            return;
        }
        if let Some(n) = self
            .nodes
            .get_mut(id.index())
            .filter(|n| n.alive && !n.queued)
        {
            n.queued = true;
            self.queued.push(id);
        }
    }

    /// The next damage is the whole screen (a font set changed under the same scale, a host that
    /// lost its kept picture).
    pub fn invalidate(&mut self) {
        self.full = true;
    }

    /// A canvas rectangle the host's overlay changed (a `Paint` painter drawn over the nodes,
    /// [`super::Overlay`]): it is repainted with the next damage.
    pub fn damage_rect(&mut self, rect: Rect) {
        if !self.full {
            self.damage.push(rect);
        }
    }

    /// Whether anything changed since the damage was last taken.
    pub fn is_dirty(&self) -> bool {
        self.full || !self.damage.is_empty() || !self.queued.is_empty()
    }

    /// The canvas rectangles to repaint since the last call, for a draw at `scale` with `fonts`:
    /// `Some(empty)` when nothing visible changed, `None` when the whole screen must be drawn
    /// (a fresh tree, a reorder, a new scale or font set, or more than half the canvas). Measures
    /// only the changed nodes.
    pub fn take_damage(&mut self, fonts: &FontSet, scale: UiScale) -> Option<Vec<Rect>> {
        let key = (
            scale.sx.to_bits(),
            scale.sy.to_bits(),
            std::ptr::from_ref(fonts) as usize,
        );
        if self.full || self.area_key != Some(key) {
            self.measure_all(fonts, scale);
            self.area_key = Some(key);
            return None;
        }
        let queued = std::mem::take(&mut self.queued);
        let mut out = std::mem::take(&mut self.damage);
        for id in queued {
            let Some(n) = self.nodes.get(id.index()).filter(|n| n.alive) else {
                continue;
            };
            let area = area_of(n, fonts, scale);
            let visible = n.visible;
            if let Some(n) = self.nodes.get_mut(id.index()) {
                n.area = Some(area);
                n.queued = false;
            }
            if visible {
                out.push(area);
            }
        }
        out.retain(|r| r.w > 0 && r.h > 0);
        out.sort_unstable_by_key(|r| (r.y, r.x, r.w, r.h));
        out.dedup();
        let canvas = u64::from(crate::CANVAS_WIDTH) * u64::from(crate::CANVAS_HEIGHT);
        let covered: u64 = out.iter().map(|r| u64::from(r.w) * u64::from(r.h)).sum();
        (covered * 100 <= canvas * PARTIAL_LIMIT_PERCENT).then_some(out)
    }

    /// Measure every live node (the first draw, a new scale) and forget all pending damage.
    fn measure_all(&mut self, fonts: &FontSet, scale: UiScale) {
        for n in self.nodes.iter_mut().filter(|n| n.alive) {
            n.area = Some(area_of(n, fonts, scale));
            n.queued = false;
        }
        self.queued.clear();
        self.damage.clear();
        self.full = false;
    }

    /// The cached area of a node (measured by the last [`Tree::take_damage`]).
    pub fn area(&self, id: NodeId) -> Option<Rect> {
        self.node(id).and_then(|n| n.area)
    }
}

/// A canvas span `(x0, x1, y0, y1)`, end exclusive.
type Span = (i32, i32, i32, i32);

/// The widest span of a button's four skins (a state change swaps between them).
pub(super) fn button_span(skins: &crate::widget::ButtonSkins) -> Option<Span> {
    [
        Some(&skins.normal),
        skins.hover.as_ref(),
        Some(&skins.pressed),
        Some(&skins.disabled),
    ]
    .into_iter()
    .flatten()
    .filter_map(Skin::span)
    .reduce(union_span)
}

/// The canvas area a node's pixels can fall in: the rule of `Screen::areas` (rectangle, skin
/// spans, the caption's measured box, the slack), cut by its clipping ancestors.
fn area_of<A>(n: &Node<A>, fonts: &FontSet, scale: UiScale) -> Rect {
    let rect = n.abs;
    if let Kind::Paragraph { caption, wrap } = &n.kind {
        // The block, and every line's measured box (the same rule as a text node per line).
        let mut span = rect_span(rect);
        for (i, line) in wrap_lines(&caption.text, *wrap).iter().enumerate() {
            let line_rect = super::draw::line_rect(rect, *wrap, i);
            span = union_span(span, rect_span(line_rect));
            if let Some(text_span) =
                caption_span(fonts, line_rect, scale, line, caption.font, caption.align)
            {
                span = union_span(span, text_span);
            }
        }
        let area = span_rect(span, SKIN_SLACK);
        return match n.clip {
            Some(clip) => intersect(area, clip),
            None => area,
        };
    }
    let (skin_span, caption): (Option<Span>, Option<(&str, u8, Align)>) = match &n.kind {
        Kind::Image(skin) => (skin.span(), None),
        Kind::Text(c) => (None, Some((c.text.as_str(), c.font, c.align))),
        Kind::Button { skins, caption } => (
            button_span(skins),
            Some((caption.text.as_str(), caption.font, Align::Centre)),
        ),
        Kind::Panel { .. } | Kind::Stretched(_) | Kind::Custom(_) | Kind::Paragraph { .. } => {
            (None, None)
        }
    };
    // A hit area that draws nothing (no skin in any state, no caption: a drop-down's
    // click-catcher over the whole canvas, a list row's) has no pixels to repaint.
    if let Kind::Button { caption, .. } = &n.kind {
        if skin_span.is_none() && caption.text.is_empty() {
            return Rect::new(0, 0, 0, 0);
        }
    }
    let mut span = rect_span(rect);
    if let Some((x0, x1, y0, y1)) = skin_span {
        span = union_span(span, (rect.x + x0, rect.x + x1, rect.y + y0, rect.y + y1));
    }
    if let Some((text, font, align)) = caption {
        if let Some(text_span) = caption_span(fonts, rect, scale, text, font, align) {
            span = union_span(span, text_span);
        }
    }
    let area = span_rect(span, SKIN_SLACK);
    match n.clip {
        Some(clip) => intersect(area, clip),
        None => area,
    }
}

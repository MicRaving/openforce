// SPDX-License-Identifier: GPL-3.0-or-later
//! A screen that keeps its picture (UI-TREE-08): the menus draw a window-sized image once and
//! repaint only what the tree's setters damaged. This replaces the shell's `ui.cache = None`,
//! `repaint_buttons` / `repaint_rects` and `Screen::marks` bookkeeping with one host.

use std::sync::Arc;

use sf_render::gpu::Frame;
use sf_render::hud::{Rect, Surface};
use sf_render::R;

use super::{verify, Release, Tree};
use crate::skin::UiScale;
use crate::text::FontSet;
use crate::viewport::Viewport;

/// What the last [`Kept::image`] call did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Painted {
    /// The kept picture was returned as it was (nothing visible changed).
    Reused,
    /// This many damage rectangles were repainted in the kept picture.
    Partial(usize),
    /// The whole screen was drawn (first draw, new window size or fonts, a structural change).
    Whole,
}

/// What a screen's host paints over its nodes (a `Paint` painter: the pre-game list, a question
/// box): called after the nodes with the surface, the fonts, the scale and, for a partial repaint,
/// the canvas rectangle the clip reaches (`None`: the whole screen). It must draw nothing outside
/// its own area, and the host reports every change of that area with [`Kept::damage_rect`].
pub type Overlay<'a> = dyn Fn(&mut Surface, &FontSet, UiScale, Option<Rect>) + 'a;

/// A screen's tree with the picture kept for the window it was drawn for.
pub struct Kept<A> {
    tree: Tree<A>,
    picture: Option<(Viewport, Arc<Frame>)>,
    clear: [u8; 4],
    last: Option<Painted>,
    /// The damage measured by [`Kept::prepare`] on the thread that lends the screen.
    pending: Option<Option<Vec<Rect>>>,
}

impl<A: Copy> Kept<A> {
    /// Keep a picture of `tree`, whose background under the nodes is opaque black.
    pub fn new(tree: Tree<A>) -> Self {
        Self {
            tree,
            picture: None,
            clear: [0, 0, 0, 255],
            last: None,
            pending: None,
        }
    }

    /// [`Kept::new`] for a layer over another picture: what the nodes and the overlay do not paint
    /// stays `clear` (transparent), and a repaint clears its rectangles to it.
    pub fn with_clear(tree: Tree<A>, clear: [u8; 4]) -> Self {
        Self {
            clear,
            ..Self::new(tree)
        }
    }

    /// Measure the damage with `fonts` now, for [`Kept::image_over`] to repaint later, possibly on
    /// another thread whose fonts would measure again (a screen lent to the warm worker: the
    /// worker draws exactly the areas the window thread's fonts reported).
    pub fn prepare(&mut self, fonts: &FontSet, view: Viewport) {
        let scale = UiScale::filling(view.width, view.height);
        self.pending = Some(self.tree.take_damage(fonts, scale));
    }

    /// An overlay area changed (see [`Overlay`]).
    pub fn damage_rect(&mut self, rect: Rect) {
        self.tree.damage_rect(rect);
    }

    /// The tree (read).
    pub fn tree(&self) -> &Tree<A> {
        &self.tree
    }

    /// The tree, to change through its setters; the damage is repainted by the next [`Kept::image`].
    pub fn tree_mut(&mut self) -> &mut Tree<A> {
        &mut self.tree
    }

    /// Whether a picture is held (for this window size).
    pub fn has_picture(&self, view: Viewport) -> bool {
        self.picture.as_ref().is_some_and(|(v, _)| *v == view)
    }

    /// Whether a picture has been drawn (for any window size) and kept.
    pub fn is_drawn(&self) -> bool {
        self.picture.is_some()
    }

    /// What the last [`Kept::image`] did.
    pub fn last_painted(&self) -> Option<Painted> {
        self.last
    }

    /// The tree and its picture moved to another thread's font set (a screen built and drawn by
    /// the warm worker): measure the nodes with `fonts` and keep the picture if it is for `view`.
    /// Anything changed since the picture was drawn must not be pending (the host adopts right
    /// after the hand-over).
    pub fn adopt(&mut self, fonts: &FontSet, view: Viewport) {
        let scale = UiScale::filling(view.width, view.height);
        self.pending = None;
        let _ = self.tree.take_damage(fonts, scale);
        if !self.has_picture(view) {
            self.picture = None;
        }
    }

    /// Forget the picture and the tree's damage: the next image is drawn whole.
    pub fn invalidate(&mut self) {
        self.picture = None;
        self.tree.invalidate();
    }

    /// The window-sized picture: the kept one with the damaged parts repainted, or a whole draw.
    /// With `OPENFORCE_WIDGET_VERIFY` set, each partial repaint is compared with a whole draw.
    pub fn image(&mut self, fonts: &FontSet, view: Viewport) -> R<Arc<Frame>> {
        self.image_over(fonts, view, &|_, _, _, _| {})
    }

    /// [`Kept::image`] for a screen with an [`Overlay`] painted over its nodes: a whole draw ends
    /// with the overlay, and every partial repaint redraws it under the same clip.
    pub fn image_over(
        &mut self,
        fonts: &FontSet,
        view: Viewport,
        overlay: &Overlay,
    ) -> R<Arc<Frame>> {
        let scale = UiScale::filling(view.width, view.height);
        let damage = match self.pending.take() {
            Some(measured) => measured,
            None => self.tree.take_damage(fonts, scale),
        };
        let kept = match self.picture.take() {
            Some((v, frame)) if v == view => Some(frame),
            _ => None,
        };
        if let (Some(rects), Some(frame)) = (&damage, &kept) {
            if rects.is_empty() {
                self.last = Some(Painted::Reused);
                self.picture = Some((view, Arc::clone(frame)));
                return Ok(Arc::clone(frame));
            }
        }
        if let (Some(rects), Some(frame)) = (damage, kept) {
            // The picture is the kept one's own unless the window still holds it (then a copy).
            let frame = Arc::try_unwrap(frame).unwrap_or_else(|shared| (*shared).clone());
            if let Ok(mut surface) = Surface::from_frame(frame) {
                self.tree
                    .repaint_over(&mut surface, fonts, scale, &rects, self.clear, overlay);
                if verify::enabled() {
                    let diff = verify::verify_repaint_over(
                        &self.tree, &surface, fonts, scale, self.clear, overlay,
                    )?;
                    if diff.differing == 0 {
                        eprintln!(
                            "spellforce: {}: partial repaint check: 0 pixel(s) differ",
                            verify::ENV
                        );
                    }
                }
                let frame = Arc::new(surface.into_frame());
                self.last = Some(Painted::Partial(rects.len()));
                self.picture = Some((view, Arc::clone(&frame)));
                return Ok(frame);
            }
        }
        let mut surface = Surface::new(view.width, view.height)?;
        surface.fill(self.clear);
        self.tree.draw_scaled(&mut surface, fonts, scale);
        overlay(&mut surface, fonts, scale, None);
        let frame = Arc::new(surface.into_frame());
        self.last = Some(Painted::Whole);
        self.picture = Some((view, Arc::clone(&frame)));
        Ok(frame)
    }

    /// One pointer event on the canvas position `(x, y)` (`(-1, -1)` = outside the canvas):
    /// `None` a move, `Some(true)` a press, `Some(false)` a release. The release's action, if any.
    pub fn pointer(&mut self, x: i32, y: i32, pressed: Option<bool>) -> Option<A> {
        match pressed {
            None => {
                self.tree.pointer_move(x, y);
                None
            }
            Some(true) => {
                self.tree.pointer_down(x, y);
                None
            }
            Some(false) => match self.tree.release(x, y) {
                Release::Action(action) => Some(action),
                _ => None,
            },
        }
    }
}

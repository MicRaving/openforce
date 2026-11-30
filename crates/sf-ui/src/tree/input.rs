// SPDX-License-Identifier: GPL-3.0-or-later
//! The one hit / hover / tooltip / drag route (UI-TREE-03). The button rules are UI-01-06 and
//! `Screen<A>`'s: half-open rectangles, the topmost node wins, a disabled node is hit (its tip
//! explains why) but never fires, a click fires on release over the pressed node.

use super::{holds, Kind, NodeId, Tree};
use crate::widget::ButtonState;

/// What a pointer release did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Release<A> {
    /// Nothing fired.
    Nothing,
    /// The released node's action.
    Action(A),
    /// An interactive node without an action was clicked.
    Clicked(NodeId),
    /// A held drag source was released over a drop target.
    Drop { from: NodeId, onto: NodeId },
}

impl<A: Copy> Tree<A> {
    /// Whether `id` is visible and the canvas point lies inside it and inside its clip.
    fn reaches(&self, id: NodeId, x: i32, y: i32) -> bool {
        self.node(id).is_some_and(|n| {
            n.visible && holds(n.abs, x, y) && n.clip.is_none_or(|c| holds(c, x, y))
        })
    }

    /// The topmost visible interactive node under a canvas position.
    pub fn hit(&self, x: i32, y: i32) -> Option<NodeId> {
        if x < 0 || y < 0 {
            return None;
        }
        self.order
            .iter()
            .rev()
            .copied()
            .find(|id| self.node(*id).is_some_and(|n| n.interactive) && self.reaches(*id, x, y))
    }

    /// The topmost visible drop target under a canvas position, other than `except`.
    pub fn drop_target_at(&self, x: i32, y: i32, except: Option<NodeId>) -> Option<NodeId> {
        if x < 0 || y < 0 {
            return None;
        }
        self.order.iter().rev().copied().find(|id| {
            Some(*id) != except
                && self.node(*id).is_some_and(|n| n.drop_target)
                && self.reaches(*id, x, y)
        })
    }

    /// The look a button has now (UI-01-06).
    pub fn button_state(&self, id: NodeId) -> ButtonState {
        let enabled = self.node(id).is_some_and(|n| n.enabled);
        if !enabled {
            ButtonState::Disabled
        } else if self.pressed == Some(id) && self.hover == Some(id) {
            ButtonState::Pressed
        } else if self.hover == Some(id) && self.pressed.is_none() {
            ButtonState::Hover
        } else {
            ButtonState::Normal
        }
    }

    /// Which of a button's skins shows: hover without a hover skin is the normal one.
    fn look(&self, id: NodeId) -> Option<u8> {
        let Some(Kind::Button { skins, .. }) = self.node(id).map(|n| &n.kind) else {
            return None;
        };
        Some(match self.button_state(id) {
            ButtonState::Normal => 0,
            ButtonState::Hover if skins.hover.is_none() => 0,
            ButtonState::Hover => 1,
            ButtonState::Pressed => 2,
            ButtonState::Disabled => 3,
        })
    }

    /// Change the pointer state and mark the buttons whose skin changes with it.
    pub(super) fn set_pointer_state(&mut self, hover: Option<NodeId>, pressed: Option<NodeId>) {
        if (hover, pressed) == (self.hover, self.pressed) {
            return;
        }
        let touched = [self.hover, self.pressed, hover, pressed];
        let before: Vec<(NodeId, Option<u8>)> = touched
            .iter()
            .flatten()
            .map(|id| (*id, self.look(*id)))
            .collect();
        self.hover = hover;
        self.pressed = pressed;
        for (id, look) in before {
            if self.look(id) != look {
                self.mark(id);
            }
        }
    }

    /// The pointer moved. Returns the hovered node.
    pub fn pointer_move(&mut self, x: i32, y: i32) -> Option<NodeId> {
        self.pointer = Some((x, y));
        let hover = self.hit(x, y);
        self.set_pointer_state(hover, self.pressed);
        self.hover
    }

    /// The primary button went down: the hovered node is pressed if it is enabled; a drag
    /// source is held.
    pub fn pointer_down(&mut self, x: i32, y: i32) {
        self.pointer = Some((x, y));
        let hover = self.hit(x, y);
        let pressed = hover.filter(|id| self.node(*id).is_some_and(|n| n.enabled));
        self.held = pressed.filter(|id| self.node(*id).is_some_and(|n| n.drag_source));
        self.set_pointer_state(hover, pressed);
    }

    /// The primary button went up: what it did.
    pub fn release(&mut self, x: i32, y: i32) -> Release<A> {
        self.pointer = Some((x, y));
        let pressed = self.pressed;
        let held = self.held.take();
        let hover = self.hit(x, y);
        self.set_pointer_state(hover, None);
        if let Some(from) = held {
            if let Some(onto) = self.drop_target_at(x, y, Some(from)) {
                return Release::Drop { from, onto };
            }
        }
        let Some(id) = pressed.filter(|p| Some(*p) == hover) else {
            return Release::Nothing;
        };
        match self.node(id).filter(|n| n.enabled) {
            Some(n) => match n.action {
                Some(a) => Release::Action(a),
                None => Release::Clicked(id),
            },
            None => Release::Nothing,
        }
    }

    /// The primary button went up: the action it fires, if any.
    pub fn pointer_up(&mut self, x: i32, y: i32) -> Option<A> {
        match self.release(x, y) {
            Release::Action(a) => Some(a),
            _ => None,
        }
    }

    /// A click (down then up at one position); the action it fires, if any.
    pub fn click(&mut self, x: i32, y: i32) -> Option<A> {
        self.pointer_down(x, y);
        self.pointer_up(x, y)
    }

    /// The hovered node.
    pub fn hover(&self) -> Option<NodeId> {
        self.hover
    }

    /// The pressed node.
    pub fn pressed(&self) -> Option<NodeId> {
        self.pressed
    }

    /// The drag source held, and the drop target under the pointer now.
    pub fn drag(&self) -> Option<(NodeId, Option<NodeId>)> {
        let held = self.held?;
        let target = self
            .pointer
            .and_then(|(x, y)| self.drop_target_at(x, y, Some(held)));
        Some((held, target))
    }

    /// The hovered node's tip, enabled or not (a HUD button's tooltip).
    pub fn hover_tip(&self) -> Option<&str> {
        self.node(self.hover?)?.tip.as_deref()
    }

    /// The hovered node's tip only when it is disabled (the menus' "why not" hint).
    pub fn hover_hint(&self) -> Option<&str> {
        let n = self.node(self.hover?)?;
        if n.enabled {
            return None;
        }
        n.tip.as_deref()
    }

    /// The hovered node's action, enabled or not.
    pub fn hover_action(&self) -> Option<A> {
        self.node(self.hover?)?.action
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The migration adapter for `Screen<A>` (UI-TREE-07): a flat tree with one root child per
//! widget, same order, the widget names as paths below the root. `sync_from_screen` follows a
//! screen its owner still rebuilds, through the setters, per event (never per frame).

use std::collections::HashMap;

use super::{Kind, NodeId, Tree, ROOT};
use crate::widget::{widget_name, Screen, Widget};

/// The widgets' names made unique in order of appearance (`x`, `x#1`, ...); an empty name is `_`.
fn local_names<A: Copy>(screen: &Screen<A>) -> Vec<String> {
    let mut seen: HashMap<&str, usize> = HashMap::new();
    screen
        .widgets()
        .iter()
        .map(|w| {
            let base = match widget_name(w) {
                "" => "_",
                name => name,
            };
            let count = seen.entry(base).or_insert(0);
            let name = if *count == 0 {
                base.to_string()
            } else {
                format!("{base}#{count}")
            };
            *count += 1;
            name
        })
        .collect()
}

/// The node kind a widget becomes.
fn kind_of<A>(widget: &Widget<A>) -> Kind {
    match widget {
        Widget::Image(i) => Kind::Image(i.skin.clone()),
        Widget::Stretched(i) => Kind::Stretched(i.skin.clone()),
        // The tree has no nine-slice node; a screen that still goes through this adapter
        // draws it stretched (nothing of the mod UI does: its screens are their own).
        Widget::Nine(i, _) => Kind::Stretched(i.skin.clone()),
        // A plain colour has no tree node either: the container that draws nothing is the
        // closest, and follow() has no setter for it.
        Widget::Fill(_) => Kind::panel(),
        Widget::Label(l) => Kind::text(l.text.clone(), l.font, l.align, l.colour),
        Widget::Button(b) => Kind::button(b.skins.clone(), b.caption.clone(), b.font, b.colour),
    }
}

/// Whether a node of `kind` can follow `widget` through setters.
fn same_class<A>(kind: &Kind, widget: &Widget<A>) -> bool {
    matches!(
        (kind, widget),
        (Kind::Image(_), Widget::Image(_))
            | (Kind::Stretched(_), Widget::Stretched(_))
            | (Kind::Stretched(_), Widget::Nine(..))
            | (Kind::Panel { .. }, Widget::Fill(_))
            | (Kind::Text(_), Widget::Label(_))
            | (Kind::Button { .. }, Widget::Button(_))
    )
}

impl<A: Copy> Tree<A> {
    /// A flat tree of `screen` (its first damage is the whole screen).
    pub fn from_screen(screen: &Screen<A>) -> Self {
        let mut tree = Tree::new(screen.name());
        tree.sync_from_screen(screen);
        tree.full = true;
        tree
    }

    /// Follow `screen` (rebuilt by its owner after an action): changed fields go through the
    /// setters, new widgets are added, vanished ones removed, the pointer state is copied. A
    /// change in the relative order of the widgets that stay is a whole repaint.
    pub fn sync_from_screen(&mut self, screen: &Screen<A>) {
        let root_name = self.name().to_string();
        let names = local_names(screen);
        let before: HashMap<NodeId, usize> = self
            .node(ROOT)
            .map(|r| {
                r.children
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (*c, i))
                    .collect()
            })
            .unwrap_or_default();
        let mut wanted: Vec<NodeId> = Vec::with_capacity(names.len());
        for (index, (widget, name)) in screen.widgets().iter().zip(&names).enumerate() {
            let existing = self.paths.get(&format!("{root_name}.{name}")).copied();
            let id = match existing {
                Some(id) if self.node(id).is_some_and(|n| same_class(&n.kind, widget)) => {
                    self.follow(id, widget);
                    id
                }
                other => {
                    if let Some(old) = other {
                        self.remove(old);
                    }
                    let rect = match widget {
                        Widget::Image(i) | Widget::Stretched(i) | Widget::Nine(i, _) => i.rect,
                        Widget::Fill(f) => f.rect,
                        Widget::Label(l) => l.rect,
                        Widget::Button(b) => b.rect,
                    };
                    match self.add_at(ROOT, name, rect, kind_of(widget)) {
                        Ok(id) => {
                            self.follow(id, widget);
                            id
                        }
                        Err(_) => continue,
                    }
                }
            };
            self.set_opacity(id, screen.veil_of(index));
            self.set_hidden(id, screen.hidden_at(index));
            wanted.push(id);
        }
        // Remove what the screen no longer has.
        let stale: Vec<NodeId> = before
            .keys()
            .copied()
            .filter(|id| !wanted.contains(id))
            .collect();
        for id in stale {
            self.remove(id);
        }
        // The survivors must keep their relative order, or the overlaps change: repaint whole.
        let mut last = None;
        for id in &wanted {
            if let Some(at) = before.get(id) {
                if last.is_some_and(|l| *at < l) {
                    self.full = true;
                }
                last = Some(*at);
            }
        }
        if let Some(root) = self.nodes.get_mut(ROOT.index()) {
            root.children = wanted.clone();
        }
        self.relayout();
        let (hover, pressed) = screen.interaction();
        let pick = |i: Option<usize>| i.and_then(|i| wanted.get(i).copied());
        self.set_pointer_state(pick(hover), pick(pressed));
    }

    /// [`Tree::sync_from_screen`] for a panel whose state changes while the pointer may be held
    /// down (the free-game lobby receives network updates between a button's press and release):
    /// when the rebuilt screen names no pressed button, a button the tree held down at the same
    /// pointer is pressed again in the rebuilt tree, so the release still fires its action. The
    /// flat proof panels keep using `sync_from_screen` and copy their own interaction.
    pub fn sync_from_screen_keeping_pressed(&mut self, screen: &Screen<A>) {
        let held = self
            .pressed
            .and_then(|id| self.node(id).map(|n| n.path.clone()))
            .zip(self.pointer);
        self.sync_from_screen(screen);
        if screen.interaction().1.is_some() {
            return;
        }
        let Some((path, (x, y))) = held else {
            return;
        };
        let Some(id) = self.paths.get(&path).copied() else {
            return;
        };
        if self.node(id).is_some_and(|n| n.enabled && n.visible) && self.hit(x, y) == Some(id) {
            let hover = self.hover;
            self.set_pointer_state(hover, Some(id));
        }
    }

    /// Copy one widget's fields into node `id` through the setters.
    fn follow(&mut self, id: NodeId, widget: &Widget<A>) {
        match widget {
            Widget::Image(i) | Widget::Stretched(i) | Widget::Nine(i, _) => {
                self.set_rect(id, i.rect);
                self.set_skin(id, i.skin.clone());
            }
            Widget::Fill(_) => {}
            Widget::Label(l) => {
                self.set_rect(id, l.rect);
                self.set_text(id, &l.text);
                self.set_colour(id, l.colour);
                self.set_font(id, l.font);
                self.set_align(id, l.align);
            }
            Widget::Button(b) => {
                self.set_rect(id, b.rect);
                self.set_button_skins(id, b.skins.clone());
                self.set_text(id, &b.caption);
                self.set_colour(id, b.colour);
                self.set_font(id, b.font);
                self.set_enabled(id, b.enabled);
                self.set_action(id, Some(b.action));
                self.set_tag(id, b.tag);
                self.set_tip(id, b.hint.clone());
            }
        }
    }
}

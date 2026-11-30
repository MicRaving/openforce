// SPDX-License-Identifier: GPL-3.0-or-later
//! The retained widget tree (`docs/spec/UI-TREE.md`, row O5-43 / M-E8, phase 0).
//!
//! A [`Tree`] holds a screen's controls as nodes under one root panel, like the engine's own
//! container tree (`CMnuContainer`, UI-01-04): a later child draws on top and wins the hit test, a
//! hidden node hides its subtree. Every node has a stable **name path** (`UiStatistics.btMode1`),
//! which is the handle of a mod layout and of the tests.
//!
//! What the tree decides and what it does not:
//!
//! * **where**: rectangles relative to the parent, from a [`LayoutTable`] (UI-TREE-02);
//! * **what the pointer touches**: one hit / hover / tooltip / drag route (UI-TREE-03, `input`);
//! * **when** pixels change: setters compare and mark the node, the marks become damage
//!   rectangles (UI-TREE-04, `damage`); nothing is hashed per frame;
//! * **not how**: the pixels come from the same `Skin` and caption code `Screen<A>` uses
//!   (UI-TREE-05, `draw`), so a tree-drawn screen equals its legacy picture (`verify`).

mod build;
mod damage;
mod draw;
mod input;
mod kept;
pub mod layout;
mod paragraph;
mod screen;
pub mod verify;

#[cfg(test)]
pub(crate) mod equiv;
#[cfg(test)]
mod proof;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::Arc;

use sf_render::hud::{Rect, Surface};

use crate::skin::{Skin, UiScale};
use crate::viewport::{CANVAS_HEIGHT, CANVAS_WIDTH};
use crate::widget::{Align, ButtonSkins};

pub use build::{ButtonSpec, CANVAS_RECT};
pub use input::Release;
pub use kept::{Kept, Overlay, Painted};
pub use layout::LayoutTable;
pub use paragraph::{wrap_lines, Wrap};

/// A node's handle in its tree. Stable for the node's life; a removed node's id is never reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(u32);

impl NodeId {
    fn index(self) -> usize {
        self.0 as usize
    }
}

/// A procedural picture (minimap, bust, bars, cooldown sweep): the owner draws it into its
/// rectangle and calls [`Tree::touch`] when its content changes.
pub trait CustomDraw: Send + Sync {
    /// Draw into `rect` (canvas pixels, absolute) at `scale`; returns the texels written.
    fn draw(&self, surface: &mut Surface, rect: Rect, scale: UiScale) -> u64;
}

/// A text in one of the engine's fonts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caption {
    pub text: String,
    /// The engine's font index (`UI-01-05`).
    pub font: u8,
    pub align: Align,
    pub colour: [u8; 3],
}

/// What a node is.
#[derive(Clone)]
pub enum Kind {
    /// A container; draws nothing itself. `clip` cuts its subtree to its rectangle.
    Panel { clip: bool },
    /// A skin drawn at its own size from the rectangle's corner.
    Image(Skin),
    /// A skin stretched to the rectangle.
    Stretched(Skin),
    /// A single-line caption in the rectangle.
    Text(Caption),
    /// Four skins by state and a centred caption (UI-01-06). Its action is the node's.
    Button {
        skins: Arc<ButtonSkins>,
        caption: Caption,
    },
    /// A procedural picture.
    Custom(Arc<dyn CustomDraw>),
    /// A caption wrapped into lines, one per `wrap.line_h` pixels down the rectangle (UI-TREE-10).
    Paragraph { caption: Caption, wrap: Wrap },
}

impl std::fmt::Debug for Kind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Kind::Panel { clip } => write!(f, "Panel {{ clip: {clip} }}"),
            Kind::Image(s) => write!(f, "Image({})", s.name()),
            Kind::Stretched(s) => write!(f, "Stretched({})", s.name()),
            Kind::Text(c) => write!(f, "Text({:?})", c.text),
            Kind::Button { caption, .. } => write!(f, "Button({:?})", caption.text),
            Kind::Custom(_) => write!(f, "Custom"),
            Kind::Paragraph { caption, .. } => write!(f, "Paragraph({:?})", caption.text),
        }
    }
}

impl Kind {
    /// A plain container.
    pub fn panel() -> Kind {
        Kind::Panel { clip: false }
    }

    /// A text node.
    pub fn text(text: impl Into<String>, font: u8, align: Align, colour: [u8; 3]) -> Kind {
        Kind::Text(Caption {
            text: text.into(),
            font,
            align,
            colour,
        })
    }

    /// A button node with a centred caption.
    pub fn button(
        skins: Arc<ButtonSkins>,
        caption: impl Into<String>,
        font: u8,
        colour: [u8; 3],
    ) -> Kind {
        Kind::Button {
            skins,
            caption: Caption {
                text: caption.into(),
                font,
                align: Align::Centre,
                colour,
            },
        }
    }

    /// A wrapped text node: `text` broken by `wrap` and drawn down the rectangle.
    pub fn paragraph(
        text: impl Into<String>,
        font: u8,
        align: Align,
        colour: [u8; 3],
        wrap: Wrap,
    ) -> Kind {
        Kind::Paragraph {
            caption: Caption {
                text: text.into(),
                font,
                align,
                colour,
            },
            wrap,
        }
    }

    fn caption(&self) -> Option<&Caption> {
        match self {
            Kind::Text(c)
            | Kind::Button { caption: c, .. }
            | Kind::Paragraph { caption: c, .. } => Some(c),
            _ => None,
        }
    }

    fn caption_mut(&mut self) -> Option<&mut Caption> {
        match self {
            Kind::Text(c)
            | Kind::Button { caption: c, .. }
            | Kind::Paragraph { caption: c, .. } => Some(c),
            _ => None,
        }
    }
}

/// One node.
#[derive(Clone, Debug)]
pub struct Node<A> {
    name: String,
    path: String,
    parent: Option<NodeId>,
    children: Vec<NodeId>,
    /// Relative to the parent's origin.
    rect: Rect,
    hidden: bool,
    opacity: u8,
    kind: Kind,
    action: Option<A>,
    tag: u32,
    enabled: bool,
    interactive: bool,
    tip: Option<String>,
    drag_source: bool,
    drop_target: bool,
    // ---- derived by `relayout` ----
    /// The rectangle on the canvas.
    abs: Rect,
    /// Neither it nor an ancestor is hidden.
    visible: bool,
    /// The canvas rectangle its clipping ancestors leave (`None`: unclipped).
    clip: Option<Rect>,
    // ---- the damage bookkeeping ----
    /// The canvas area its pixels can fall in, for the scale of [`Tree::area_key`].
    area: Option<Rect>,
    queued: bool,
    alive: bool,
}

impl<A> Node<A> {
    /// The segment of the node's path.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// The full name path.
    pub fn path(&self) -> &str {
        &self.path
    }
    pub fn parent(&self) -> Option<NodeId> {
        self.parent
    }
    pub fn children(&self) -> &[NodeId] {
        &self.children
    }
    /// The rectangle relative to the parent.
    pub fn rect(&self) -> Rect {
        self.rect
    }
    /// The rectangle on the canvas.
    pub fn canvas_rect(&self) -> Rect {
        self.abs
    }
    pub fn is_hidden(&self) -> bool {
        self.hidden
    }
    /// Neither the node nor an ancestor is hidden.
    pub fn is_visible(&self) -> bool {
        self.visible
    }
    pub fn opacity(&self) -> u8 {
        self.opacity
    }
    pub fn kind(&self) -> &Kind {
        &self.kind
    }
    /// The caption of a text or button node.
    pub fn text(&self) -> Option<&str> {
        self.kind.caption().map(|c| c.text.as_str())
    }
    pub fn action(&self) -> Option<&A> {
        self.action.as_ref()
    }
    pub fn tag(&self) -> u32 {
        self.tag
    }
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }
    pub fn is_interactive(&self) -> bool {
        self.interactive
    }
    pub fn tip(&self) -> Option<&str> {
        self.tip.as_deref()
    }
}

/// Why a node could not be added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeError {
    /// The path is in use.
    Duplicate(String),
    /// The layout table has no row for the path (below the root).
    NoRow(String),
    /// The parent id is not a live node.
    NoParent,
}

impl std::fmt::Display for TreeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TreeError::Duplicate(p) => write!(f, "the name path {p} is in use"),
            TreeError::NoRow(p) => write!(f, "the layout table has no row {p}"),
            TreeError::NoParent => write!(f, "the parent is not a node of the tree"),
        }
    }
}

/// A screen's retained widget tree. `A` is the screen's action type.
#[derive(Clone, Debug)]
pub struct Tree<A> {
    nodes: Vec<Node<A>>,
    paths: HashMap<String, NodeId>,
    /// Live nodes in draw order (pre-order).
    order: Vec<NodeId>,
    layout: LayoutTable,
    hover: Option<NodeId>,
    pressed: Option<NodeId>,
    /// The drag source held since pointer-down.
    held: Option<NodeId>,
    pointer: Option<(i32, i32)>,
    /// Old areas of changed nodes.
    damage: Vec<Rect>,
    /// Nodes whose new area is still to be measured.
    queued: Vec<NodeId>,
    /// The next damage is the whole screen.
    full: bool,
    /// The scale and font set the cached areas were measured for.
    area_key: Option<(u32, u32, usize)>,
}

const ROOT: NodeId = NodeId(0);

/// A step of the layout walk: the node, its parent's canvas origin, whether the parent is
/// visible, and the parent's clip.
type Walk = (NodeId, (i32, i32), bool, Option<Rect>);

impl<A: Copy> Tree<A> {
    /// An empty tree whose root panel, called `name`, covers the canvas.
    pub fn new(name: impl Into<String>) -> Self {
        Self::with_layout(name, LayoutTable::default())
    }

    /// An empty tree whose nodes take their rectangles from `layout` ([`Tree::add`]).
    pub fn with_layout(name: impl Into<String>, layout: LayoutTable) -> Self {
        let name = name.into();
        let canvas = Rect::new(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT);
        let root = Node {
            name: name.clone(),
            path: name.clone(),
            parent: None,
            children: Vec::new(),
            rect: canvas,
            hidden: false,
            opacity: 255,
            kind: Kind::panel(),
            action: None,
            tag: 0,
            enabled: true,
            interactive: false,
            tip: None,
            drag_source: false,
            drop_target: false,
            abs: canvas,
            visible: true,
            clip: None,
            area: None,
            queued: false,
            alive: true,
        };
        let mut paths = HashMap::new();
        paths.insert(name, ROOT);
        Self {
            nodes: vec![root],
            paths,
            order: vec![ROOT],
            layout,
            hover: None,
            pressed: None,
            held: None,
            pointer: None,
            damage: Vec::new(),
            queued: Vec::new(),
            full: true,
            area_key: None,
        }
    }

    /// The root panel.
    pub fn root(&self) -> NodeId {
        ROOT
    }

    /// The root's name (the screen's name, the first segment of every path).
    pub fn name(&self) -> &str {
        self.nodes.first().map_or("", |n| n.name.as_str())
    }

    /// The live node `id`.
    pub fn node(&self, id: NodeId) -> Option<&Node<A>> {
        self.nodes.get(id.index()).filter(|n| n.alive)
    }

    fn node_mut(&mut self, id: NodeId) -> Option<&mut Node<A>> {
        self.nodes.get_mut(id.index()).filter(|n| n.alive)
    }

    /// The node at a name path: the full path (`UiStatistics.btMode1`) or the path below the
    /// root (`btMode1`).
    pub fn id(&self, path: &str) -> Option<NodeId> {
        if let Some(id) = self.paths.get(path) {
            return Some(*id);
        }
        if let Some(id) = self.paths.get(&format!("{}.{path}", self.name())) {
            return Some(*id);
        }
        // The flat name a legacy mod layout uses: the one node whose last segment it is.
        if path.is_empty() || path.contains('.') {
            return None;
        }
        let mut found = None;
        for n in self.nodes.iter().enumerate().filter(|(_, n)| n.alive) {
            if n.1.name == path {
                if found.is_some() {
                    return None;
                }
                found = Some(NodeId(u32::try_from(n.0).ok()?));
            }
        }
        found
    }

    /// The node at a name path ([`Tree::id`]).
    pub fn find(&self, path: &str) -> Option<&Node<A>> {
        self.id(path).and_then(|id| self.node(id))
    }

    /// The path of `id` below the root (`btMode1`; the root's is empty).
    pub fn local_path(&self, id: NodeId) -> Option<&str> {
        let node = self.node(id)?;
        let root = self.name();
        Some(
            node.path
                .strip_prefix(root)
                .and_then(|p| p.strip_prefix('.'))
                .unwrap_or(""),
        )
    }

    /// The live nodes in draw order (the root first).
    pub fn order(&self) -> &[NodeId] {
        &self.order
    }

    /// The visible button nodes in draw order (the scenario harness aims at them by action).
    pub fn buttons(&self) -> impl Iterator<Item = &Node<A>> {
        self.order
            .iter()
            .filter_map(|id| self.node(*id))
            .filter(|n| n.visible && matches!(n.kind, Kind::Button { .. }))
    }

    /// The first live node with this tag (a button's tag, UI-01-04), visible or not.
    pub fn find_tag(&self, tag: u32) -> Option<&Node<A>> {
        self.order
            .iter()
            .filter_map(|id| self.node(*id))
            .find(|n| matches!(n.kind, Kind::Button { .. }) && n.tag == tag)
    }

    /// How many live nodes the tree holds, the root included.
    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// Whether the tree holds only its root.
    pub fn is_empty(&self) -> bool {
        self.order.len() <= 1
    }

    /// The base layout table the tree was built from.
    pub fn layout(&self) -> &LayoutTable {
        &self.layout
    }

    /// Add a node under `parent`, placed by the layout table's row for its path below the root.
    pub fn add(&mut self, parent: NodeId, name: &str, kind: Kind) -> Result<NodeId, TreeError> {
        let path = self.child_path(parent, name)?;
        let local = path
            .strip_prefix(self.name())
            .and_then(|p| p.strip_prefix('.'))
            .unwrap_or(&path)
            .to_string();
        let rect = self.layout.get(&local).ok_or(TreeError::NoRow(local))?;
        self.add_at(parent, name, rect, kind)
    }

    /// Add a node under `parent` on top of its siblings, at `rect` (relative to the parent).
    pub fn add_at(
        &mut self,
        parent: NodeId,
        name: &str,
        rect: Rect,
        kind: Kind,
    ) -> Result<NodeId, TreeError> {
        let at = self.node(parent).map_or(0, |p| p.children.len());
        self.insert_at(parent, at, name, rect, kind)
    }

    /// Insert a node as the `position`-th child of `parent` (later children draw on top).
    pub fn insert_at(
        &mut self,
        parent: NodeId,
        position: usize,
        name: &str,
        rect: Rect,
        kind: Kind,
    ) -> Result<NodeId, TreeError> {
        let path = self.child_path(parent, name)?;
        let id = NodeId(u32::try_from(self.nodes.len()).map_err(|_| TreeError::NoParent)?);
        let interactive = matches!(kind, Kind::Button { .. });
        self.nodes.push(Node {
            name: name.to_string(),
            path: path.clone(),
            parent: Some(parent),
            children: Vec::new(),
            rect,
            hidden: false,
            opacity: 255,
            kind,
            action: None,
            tag: 0,
            enabled: true,
            interactive,
            tip: None,
            drag_source: false,
            drop_target: false,
            abs: rect,
            visible: true,
            clip: None,
            area: None,
            queued: false,
            alive: true,
        });
        self.paths.insert(path, id);
        if let Some(p) = self.node_mut(parent) {
            let at = position.min(p.children.len());
            p.children.insert(at, id);
        }
        self.relayout();
        // A new node has no old area: only its new one is damage.
        self.queue_new(id);
        Ok(id)
    }

    fn child_path(&self, parent: NodeId, name: &str) -> Result<String, TreeError> {
        let parent = self.node(parent).ok_or(TreeError::NoParent)?;
        let path = format!("{}.{name}", parent.path);
        if self.paths.contains_key(&path) {
            return Err(TreeError::Duplicate(path));
        }
        Ok(path)
    }

    /// Remove `id` and its subtree (not the root). Their areas become damage.
    pub fn remove(&mut self, id: NodeId) -> bool {
        if id == ROOT || self.node(id).is_none() {
            return false;
        }
        self.mark_subtree(id);
        let subtree = self.subtree(id);
        if let Some(parent) = self.node(id).and_then(|n| n.parent) {
            if let Some(p) = self.node_mut(parent) {
                p.children.retain(|c| *c != id);
            }
        }
        for gone in subtree {
            if let Some(n) = self.nodes.get_mut(gone.index()) {
                n.alive = false;
                n.queued = false;
                let path = std::mem::take(&mut n.path);
                self.paths.remove(&path);
            }
            for slot in [&mut self.hover, &mut self.pressed, &mut self.held] {
                if *slot == Some(gone) {
                    *slot = None;
                }
            }
        }
        self.queued
            .retain(|q| self.nodes.get(q.index()).is_some_and(|n| n.alive));
        self.relayout();
        true
    }

    /// `id` and every node below it, in draw order.
    pub fn subtree(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![id];
        while let Some(at) = stack.pop() {
            let Some(n) = self.node(at) else { continue };
            out.push(at);
            stack.extend(n.children.iter().rev().copied());
        }
        out
    }

    /// Recompute the canvas rectangles, visibility, clips and the draw order (after a structural,
    /// rectangle or visibility change; never per frame).
    fn relayout(&mut self) {
        let mut order = Vec::with_capacity(self.order.len() + 1);
        let mut stack: Vec<Walk> = vec![(ROOT, (0, 0), true, None)];
        while let Some((id, (ox, oy), parent_visible, parent_clip)) = stack.pop() {
            let Some(n) = self.nodes.get_mut(id.index()).filter(|n| n.alive) else {
                continue;
            };
            let abs = Rect::new(
                ox.saturating_add(n.rect.x),
                oy.saturating_add(n.rect.y),
                n.rect.w,
                n.rect.h,
            );
            n.abs = abs;
            n.visible = parent_visible && !n.hidden;
            n.clip = parent_clip;
            let own_clip = match n.kind {
                Kind::Panel { clip: true } => Some(match parent_clip {
                    Some(c) => intersect(c, abs),
                    None => abs,
                }),
                _ => parent_clip,
            };
            order.push(id);
            for child in n.children.iter().rev() {
                stack.push((*child, (abs.x, abs.y), n.visible, own_clip));
            }
        }
        self.order = order;
    }

    // ---- setters: compare, and mark only what changes the picture (UI-TREE-04) ----

    /// Replace the caption of a text or button node.
    pub fn set_text(&mut self, id: NodeId, text: &str) -> bool {
        let changed = self
            .node(id)
            .and_then(|n| n.kind.caption())
            .is_some_and(|c| c.text != text);
        if changed {
            self.mark(id);
            if let Some(c) = self.node_mut(id).and_then(|n| n.kind.caption_mut()) {
                c.text = text.to_string();
            }
        }
        changed
    }

    /// [`Tree::set_text`] by path.
    pub fn set_text_at(&mut self, path: &str, text: &str) -> bool {
        self.id(path).is_some_and(|id| self.set_text(id, text))
    }

    /// Recolour a caption.
    pub fn set_colour(&mut self, id: NodeId, colour: [u8; 3]) -> bool {
        self.set_caption_field(id, |c| {
            let changed = c.colour != colour;
            c.colour = colour;
            changed
        })
    }

    /// Change a caption's font.
    pub fn set_font(&mut self, id: NodeId, font: u8) -> bool {
        self.set_caption_field(id, |c| {
            let changed = c.font != font;
            c.font = font;
            changed
        })
    }

    /// Change a caption's alignment.
    pub fn set_align(&mut self, id: NodeId, align: Align) -> bool {
        self.set_caption_field(id, |c| {
            let changed = c.align != align;
            c.align = align;
            changed
        })
    }

    fn set_caption_field(&mut self, id: NodeId, apply: impl FnOnce(&mut Caption) -> bool) -> bool {
        let Some(mut caption) = self.node(id).and_then(|n| n.kind.caption()).cloned() else {
            return false;
        };
        if !apply(&mut caption) {
            return false;
        }
        self.mark(id);
        if let Some(c) = self.node_mut(id).and_then(|n| n.kind.caption_mut()) {
            *c = caption;
        }
        true
    }

    /// Move or resize a node (relative to its parent); its subtree moves with it.
    pub fn set_rect(&mut self, id: NodeId, rect: Rect) -> bool {
        if self.node(id).is_none_or(|n| n.rect == rect) {
            return false;
        }
        self.mark_subtree(id);
        if let Some(n) = self.node_mut(id) {
            n.rect = rect;
        }
        self.relayout();
        self.requeue_subtree(id);
        true
    }

    /// Hide or show a node and its subtree (SetVisible, UI-01-04).
    pub fn set_hidden(&mut self, id: NodeId, hidden: bool) -> bool {
        if id == ROOT || self.node(id).is_none_or(|n| n.hidden == hidden) {
            return false;
        }
        self.mark_subtree(id);
        if let Some(n) = self.node_mut(id) {
            n.hidden = hidden;
        }
        self.relayout();
        let gone = |slot: Option<NodeId>, tree: &Self| {
            slot.filter(|s| tree.node(*s).is_some_and(|n| n.visible))
        };
        self.hover = gone(self.hover, self);
        self.pressed = gone(self.pressed, self);
        self.held = gone(self.held, self);
        self.requeue_subtree(id);
        true
    }

    /// Enable or disable a node: a disabled button draws its disabled skin and never fires.
    pub fn set_enabled(&mut self, id: NodeId, enabled: bool) -> bool {
        let Some(n) = self.node(id) else { return false };
        if n.enabled == enabled {
            return false;
        }
        let looks = matches!(n.kind, Kind::Button { .. });
        if looks {
            self.mark(id);
        }
        if let Some(n) = self.node_mut(id) {
            n.enabled = enabled;
        }
        if !enabled && self.pressed == Some(id) {
            self.pressed = None;
        }
        true
    }

    /// Replace the skin of an image or stretched node.
    pub fn set_skin(&mut self, id: NodeId, skin: Skin) -> bool {
        let same = match self.node(id).map(|n| &n.kind) {
            Some(Kind::Image(s) | Kind::Stretched(s)) => same_skin(s, &skin),
            _ => return false,
        };
        if same {
            return false;
        }
        self.mark(id);
        if let Some(Kind::Image(s) | Kind::Stretched(s)) = self.node_mut(id).map(|n| &mut n.kind) {
            *s = skin;
        }
        true
    }

    /// Replace a button's skins.
    pub fn set_button_skins(&mut self, id: NodeId, skins: Arc<ButtonSkins>) -> bool {
        let same = match self.node(id).map(|n| &n.kind) {
            Some(Kind::Button { skins: old, .. }) => same_button_skins(old, &skins),
            _ => return false,
        };
        if same {
            return false;
        }
        self.mark(id);
        if let Some(Kind::Button { skins: old, .. }) = self.node_mut(id).map(|n| &mut n.kind) {
            *old = skins;
        }
        true
    }

    /// Draw a node at `opacity` (the alpha pass of a panel, UI-01-20).
    pub fn set_opacity(&mut self, id: NodeId, opacity: u8) -> bool {
        if self.node(id).is_none_or(|n| n.opacity == opacity) {
            return false;
        }
        self.mark(id);
        if let Some(n) = self.node_mut(id) {
            n.opacity = opacity;
        }
        true
    }

    /// Replace a node's kind (a different look altogether).
    pub fn set_kind(&mut self, id: NodeId, kind: Kind) -> bool {
        if self.node(id).is_none() {
            return false;
        }
        self.mark(id);
        let clips = matches!(kind, Kind::Panel { clip: true });
        let was_clip = matches!(
            self.node(id).map(|n| &n.kind),
            Some(Kind::Panel { clip: true })
        );
        if let Some(n) = self.node_mut(id) {
            n.kind = kind;
        }
        if clips != was_clip {
            self.mark_subtree(id);
            self.relayout();
            self.requeue_subtree(id);
        }
        true
    }

    /// A custom node's content changed: repaint its area.
    pub fn touch(&mut self, id: NodeId) {
        self.mark(id);
    }

    /// The action a node fires (no damage: it does not change the picture).
    pub fn set_action(&mut self, id: NodeId, action: Option<A>) {
        if let Some(n) = self.node_mut(id) {
            n.action = action;
        }
    }

    /// The engine's tag (`UI-01-04`, the modal result).
    pub fn set_tag(&mut self, id: NodeId, tag: u32) {
        if let Some(n) = self.node_mut(id) {
            n.tag = tag;
        }
    }

    /// The node's tooltip (enabled or not; a disabled node's tip is its "why not" hint).
    pub fn set_tip(&mut self, id: NodeId, tip: Option<String>) {
        if let Some(n) = self.node_mut(id) {
            n.tip = tip;
        }
    }

    /// Whether the pointer hits the node (a button always does).
    pub fn set_interactive(&mut self, id: NodeId, interactive: bool) {
        if let Some(n) = self.node_mut(id) {
            n.interactive = interactive;
        }
        if !interactive && self.hover == Some(id) {
            self.hover = None;
        }
    }

    /// Whether the node can be dragged and whether something can be dropped on it.
    pub fn set_drag(&mut self, id: NodeId, source: bool, target: bool) {
        if let Some(n) = self.node_mut(id) {
            n.drag_source = source;
            n.drop_target = target;
        }
    }

    /// The current rectangles of every node below the root, by path (the editor's export).
    pub fn layout_table(&self) -> LayoutTable {
        let mut table = LayoutTable::default();
        for id in &self.order {
            if *id == ROOT {
                continue;
            }
            if let (Some(path), Some(n)) = (self.local_path(*id), self.node(*id)) {
                table.insert(path, n.rect);
            }
        }
        table
    }
}

/// The overlap of two rectangles (empty when they do not meet).
fn intersect(a: Rect, b: Rect) -> Rect {
    let (ax0, ax1, ay0, ay1) = crate::widget::rect_span(a);
    let (bx0, bx1, by0, by1) = crate::widget::rect_span(b);
    let (x0, y0) = (ax0.max(bx0), ay0.max(by0));
    let (x1, y1) = (ax1.min(bx1), ay1.min(by1));
    Rect::new(
        x0,
        y0,
        u32::try_from(x1.saturating_sub(x0)).unwrap_or(0),
        u32::try_from(y1.saturating_sub(y0)).unwrap_or(0),
    )
}

/// Whether `rect` holds the canvas point (half-open).
fn holds(rect: Rect, x: i32, y: i32) -> bool {
    let (x0, x1, y0, y1) = crate::widget::rect_span(rect);
    x >= x0 && x < x1 && y >= y0 && y < y1
}

/// Two skins paint alike (their looks hash alike; called per change, never per frame).
fn same_skin(a: &Skin, b: &Skin) -> bool {
    use std::hash::Hasher;
    let mut ha = std::collections::hash_map::DefaultHasher::new();
    let mut hb = std::collections::hash_map::DefaultHasher::new();
    a.hash_look(&mut ha);
    b.hash_look(&mut hb);
    ha.finish() == hb.finish()
}

fn same_button_skins(a: &Arc<ButtonSkins>, b: &Arc<ButtonSkins>) -> bool {
    if Arc::ptr_eq(a, b) {
        return true;
    }
    let pair = |x: Option<&Skin>, y: Option<&Skin>| match (x, y) {
        (Some(x), Some(y)) => same_skin(x, y),
        (None, None) => true,
        _ => false,
    };
    same_skin(&a.normal, &b.normal)
        && pair(a.hover.as_ref(), b.hover.as_ref())
        && same_skin(&a.pressed, &b.pressed)
        && same_skin(&a.disabled, &b.disabled)
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Helpers for the screen builders (UI-TREE-02, UI-TREE-09): a button with all its fields in one
//! call, and a group panel that spans the canvas so its children keep canvas coordinates.

use std::sync::Arc;

use sf_render::hud::Rect;

use super::{Kind, NodeId, Tree, TreeError};
use crate::viewport::{CANVAS_HEIGHT, CANVAS_WIDTH};
use crate::widget::ButtonSkins;

/// Everything a button node carries.
#[derive(Clone)]
pub struct ButtonSpec<A> {
    pub skins: Arc<ButtonSkins>,
    pub caption: String,
    pub font: u8,
    pub colour: [u8; 3],
    pub action: A,
    pub tag: u32,
    pub enabled: bool,
    /// The tooltip; for a disabled button the "why not" hint.
    pub tip: Option<String>,
}

/// The rectangle of a group panel that spans the canvas.
pub const CANVAS_RECT: Rect = Rect {
    x: 0,
    y: 0,
    w: CANVAS_WIDTH,
    h: CANVAS_HEIGHT,
};

impl<A: Copy> Tree<A> {
    /// Add a button under `parent`, placed by the layout table's row, with its action, tag,
    /// enabled state and tip set.
    pub fn add_button(
        &mut self,
        parent: NodeId,
        name: &str,
        spec: ButtonSpec<A>,
    ) -> Result<NodeId, TreeError> {
        let id = self.add(
            parent,
            name,
            Kind::button(spec.skins, spec.caption, spec.font, spec.colour),
        )?;
        self.set_action(id, Some(spec.action));
        self.set_tag(id, spec.tag);
        self.set_enabled(id, spec.enabled);
        self.set_tip(id, spec.tip);
        Ok(id)
    }

    /// Add an invisible group panel under `parent`, placed by the layout table's row.
    pub fn add_group(&mut self, parent: NodeId, name: &str) -> Result<NodeId, TreeError> {
        self.add(parent, name, Kind::panel())
    }
}

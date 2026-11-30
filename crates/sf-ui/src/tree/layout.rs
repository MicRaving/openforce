// SPDX-License-Identifier: GPL-3.0-or-later
//! A screen's layout as data (UI-TREE-02): one row per node, addressed by its name path below the
//! root, the rectangle relative to the parent. No layout engine: the original places every
//! control absolutely on the 1024 x 768 canvas (UI-01-02); a mod layout overrides rows.

use std::collections::BTreeMap;

use sf_render::hud::Rect;

/// Rows `path below the root -> rectangle relative to the parent`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LayoutTable {
    rows: BTreeMap<String, Rect>,
}

impl LayoutTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// The table with one more row (a builder's constants).
    #[must_use]
    pub fn row(mut self, path: &str, rect: Rect) -> Self {
        self.insert(path, rect);
        self
    }

    /// Set a row.
    pub fn insert(&mut self, path: &str, rect: Rect) {
        self.rows.insert(path.to_string(), rect);
    }

    /// The row of `path`.
    pub fn get(&self, path: &str) -> Option<Rect> {
        self.rows.get(path).copied()
    }

    /// Every row, by path.
    pub fn rows(&self) -> impl Iterator<Item = (&str, Rect)> {
        self.rows.iter().map(|(p, r)| (p.as_str(), *r))
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

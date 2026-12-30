// SPDX-License-Identifier: GPL-3.0-or-later
//! The spell icons the command row and the quick spell bar have shown, kept by the name of their
//! mesh (PERF-01-R27-perf207-6). The bars are listed again whenever the selection or a memory
//! changes, on the window's thread; an icon read and cut once is not read again. The load fills it
//! with the icons the heroes' memories need ([`crate::hud::Hud::prepare_spell_icons`]).

use std::collections::BTreeMap;

use crate::assets::AssetLoader;
use crate::skin::Skin;

/// One icon as the two bars draw it.
#[derive(Clone, Debug)]
struct Icon {
    /// The command row's: the mesh as it is.
    whole: Skin,
    /// The quick spell bar's: cut out of its atlas.
    cut: Skin,
}

/// The icons kept.
#[derive(Clone, Debug, Default)]
pub(crate) struct SpellIcons {
    kept: BTreeMap<String, Icon>,
}

impl SpellIcons {
    fn icon(&mut self, loader: &mut AssetLoader, mesh: &str) -> Option<&Icon> {
        if !self.kept.contains_key(mesh) {
            let whole = Skin::load(loader, mesh).ok()?;
            let cut = whole.cropped();
            self.kept.insert(mesh.to_string(), Icon { whole, cut });
        }
        self.kept.get(mesh)
    }

    /// The icon of `mesh` for the command row, read through `loader` the first time.
    pub(crate) fn whole(&mut self, loader: &mut AssetLoader, mesh: &str) -> Option<Skin> {
        self.icon(loader, mesh).map(|i| i.whole.clone())
    }

    /// The icon of `mesh` for the quick spell bar, read through `loader` the first time.
    pub(crate) fn cut(&mut self, loader: &mut AssetLoader, mesh: &str) -> Option<Skin> {
        self.icon(loader, mesh).map(|i| i.cut.clone())
    }

    /// Let go of every icon: the art they were read from has changed.
    pub(crate) fn clear(&mut self) {
        self.kept.clear();
    }
}

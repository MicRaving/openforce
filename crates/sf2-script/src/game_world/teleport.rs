// SPDX-License-Identifier: GPL-3.0-or-later
//! `CutsceneFigureTeleportBack` (`CScriptActionTeleport2StoredPosition`, `SF2-SCRIPT-CMD-FIGUREBACK`)
//! and the store the teleport leaves (`SF2-WORLD-TELEPORTBACK`).
//!
//! `src: 0x00A34980 [decomp]` (the execute) looks the tag's stored point up and moves every figure
//! carrying the tag there when one is stored; a tag that never teleported is left alone. The point
//! is written by `CutsceneFigureTeleport{,ToEntity}`'s own execute (`src: 0x00A35660 [decomp]`):
//! before it moves the figure it records the position the tag stands at.

use crate::arg::Arg;
use sf2_game::EntityClass;

use super::GameWorld;

impl GameWorld {
    /// `FigureTeleport{,ToEntity}`: remember where the tag's figure stands before moving it
    /// (`src: 0x00A35660` stores it under the tag string of the resolved figure, then
    /// `0x008630D0 [decomp]` moves every figure carrying the tag).
    pub(crate) fn remember_position(&mut self, tag: &str) {
        let at = self
            .world
            .living_tagged(tag)
            .find(|entity| entity.class == EntityClass::Figure)
            .map(|entity| [entity.position[0], entity.position[2]]);
        if let Some(at) = at {
            self.world.store_position(tag, at);
        }
    }

    /// `CutsceneFigureTeleportBack{Tag}`: the figures carrying the tag go back to the point the last
    /// teleport took them from (`src: 0x00A34980` -> `0x008630D0 [decomp]`); the store keeps the
    /// point, so a second back moves them there again.
    pub(crate) fn teleport_back(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        let Some(at) = self.world.stored_position(tag) else {
            return;
        };
        for id in self.living_figures(tag) {
            self.world.teleport(id, at);
        }
    }
}

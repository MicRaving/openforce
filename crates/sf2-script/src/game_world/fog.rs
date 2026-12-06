// SPDX-License-Identifier: GPL-3.0-or-later
//! `FogOfWarCloak{FogOfWarId}` (`SF2-SCRIPT-CMD-FOWCOVER`): covers the fog the id revealed again.
//!
//! The definition (`gdsactionsfx.lua`, bind site `0x009B2C4D [surface]`) builds
//! `CScriptActionFOWCover(int fog_id)`; Execute `0x00A212B0 [decomp]` hands the id at the action's
//! `+0xC` to `0x00984960 [decomp]`, which posts it to the session's fog mask
//! (`0x00984280(handler, id)`) - the counterpart of `FogOfWarReveal`, which records a reveal under
//! the same id.
//!
//! The world keeps the reveals **by fog-of-war id** (`sf2_game::ScriptFlags::reveals`), so this is
//! the shape the fog lane reads: an id with reveals is uncovered ground, an id without is dark, and
//! covering drops that id's list. A later reveal under the same id applies again, exactly as the
//! engine's new reveal does.

use crate::arg::Arg;

use super::GameWorld;

impl GameWorld {
    /// `FogOfWarCloak{FogOfWarId}` (`CScriptActionFOWCover`, Execute `0x00A212B0` → `0x00984960
    /// [decomp]`): the ground that id revealed is covered again.
    pub(crate) fn fow_cover(&mut self, args: &[Arg]) {
        let Some(fog) = args.first().and_then(Arg::as_int) else {
            return;
        };
        self.world.script_flags_mut().cover_fog(fog);
    }
}

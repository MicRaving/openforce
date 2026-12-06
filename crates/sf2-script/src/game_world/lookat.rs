// SPDX-License-Identifier: GPL-3.0-or-later
//! The third-person camera's look direction (`AvatarFollowCameraDirectionUpdate`,
//! `SF2-SCRIPT-CMD-LOOKBEHIND`).
//!
//! `AvatarFollowCameraDirectionUpdate{Tag}` builds
//! `CScriptActionThirdPersonFigureLookAtDirection(string)` (`0x00CF3708 [rtti]`). Execute
//! `0x00A20FD0 [decomp]` broadcasts the tag through the session hub's camera listener
//! (`0x00984910 [decomp]` -> `0x00984280`, the hub's per-event dispatch, with the event thunk
//! `0x00983D20`; `SF2-CUT-HUB`), so the picture turns the follow camera to stand exactly behind
//! that figure. It is a request for the camera and changes no figure and no world state.
//!
//! The port records it in [`crate::Staging::camera_behind`], the last request winning, like the
//! still camera and the camera track beside it.

use crate::arg::Arg;

use super::GameWorld;

impl GameWorld {
    /// `AvatarFollowCameraDirectionUpdate{Tag}` (`CScriptActionThirdPersonFigureLookAtDirection`,
    /// Execute `0x00A20FD0`): put the third-person camera behind the tag.
    pub(crate) fn follow_camera_behind(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        self.staging.camera_behind = Some(tag.to_string());
    }
}

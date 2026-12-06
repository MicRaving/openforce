// SPDX-License-Identifier: GPL-3.0-or-later
//! The camera track's handlers (`SF2-CUT-TRACK`, `SF2-CUT-STILL`, `SF2-CUT-TUTORIALCAM`).
//!
//! Every camera script action is a thin wrapper on the session hub (`SF2-CUT-HUB`): the track
//! controller keeps a list of takes and one clock, and steps it (`src: 0x007477D0 [decomp]`).
//! The world keeps that list in [`super::Staging::camera`] so a save carries it and the app can
//! sample it through [`super::Staging::tick`]. The handlers here only feed it.

use sf2_game::cutscene::{ListedTake, TutorialCamera};
use sf2_game::TICK_MS;

use super::{number, text_or, GameWorld};
use crate::arg::Arg;

impl GameWorld {
    /// The game clock in seconds: the world's 100 ms tick (`SF2-WORLD-TICK`). The camera track
    /// takes this clock, so a replay samples the same take at the same tick.
    pub(super) fn now_seconds(&self) -> f64 {
        self.world.tick() as f64 * f64::from(TICK_MS) / 1000.0
    }

    /// The take's file, through the install source the campaign attached (`set_take_files`).
    /// `None` when no source is attached or the file is missing; the take is then recorded
    /// without geometry, never invented.
    fn take_bytes(&self, name: &str) -> Option<Vec<u8>> {
        self.take_files.as_ref().and_then(|files| files(name))
    }

    /// A take as the world keeps it: the script's record plus its file when the source has one.
    fn listed_take(&self, name: &str, tag: &str, target: &str) -> ListedTake {
        let mut take = ListedTake::unresolved(name, tag, target);
        if let Some(bytes) = self.take_bytes(name) {
            take.take = ListedTake::parse(name, &bytes);
            if let Some(resolved) = &take.take {
                take.duration = resolved.duration();
            }
        }
        take
    }

    /// `CameraTakeAddToTrack{File, Tag, TargetTag}` (`CScriptActionAddCameraTake`,
    /// `src: 0x00A20780 [decomp]`, hub slot `+0x54`): append one take to the pending list. The
    /// two tags are the runtime binding (`"default"` in 702 of the 703 SW calls); whether they
    /// override the file's own `ScriptTag` is open (`SF2-CUT-TAKE-SPACE` P2), so they are
    /// recorded and the file's tracks are sampled as they are.
    pub(super) fn add_camera_take(&mut self, args: &[Arg]) {
        let name = text_or(args, 0);
        if name.is_empty() {
            return;
        }
        let take = self.listed_take(name, text_or(args, 1), text_or(args, 2));
        self.staging.camera.add(take);
    }

    /// `CameraTrackPlay{}` (`CScriptActionCameraTrackBegin`, `src: 0x00A20A30 [decomp]`, hub slot
    /// `+0x58`): start the clock; the takes added since the last clear play in order.
    pub(super) fn play_camera_track(&mut self) {
        self.staging.camera.play(self.now_seconds());
    }

    /// `CameraTrackClear{}` (`CScriptActionCameraTrackEnd`, `src: 0x00A20B00 [decomp]`, hub slot
    /// `+0x5C`): empty the pending list. It is not the cutscene's end (`SF2-CUT-END`).
    pub(super) fn clear_camera_track(&mut self) {
        self.staging.camera.clear();
    }

    /// `CameraSet{X, Y, Z, LookAtX, LookAtY, LookAtZ}` (`CScriptActionSetStillCamera`,
    /// `src: 0x00A20420 [decomp]`, hub slot `+0x04`): an unmoving camera at a point looking at a
    /// point (`GdsActionsCutscene.lua`, the six coordinate parameters in that order).
    pub(super) fn set_still_camera(&mut self, args: &[Arg]) {
        let at = [number(args, 0), number(args, 1), number(args, 2)];
        let look_at = [number(args, 3), number(args, 4), number(args, 5)];
        self.staging.camera.set_still(at, look_at);
    }

    /// `CameraStop{}` (`CScriptActionStopStillCamera`, `src: 0x00A20470 [decomp]`, hub slot
    /// `+0x08`): drop the still camera. The take track keeps playing (`SF2-CUT-END`).
    pub(super) fn stop_still_camera(&mut self) {
        self.staging.camera.stop_still();
    }

    /// `SetCamera(string, value)` (`CScriptActionSetCamera`, `src: 0x00A20E00 [decomp]`, hub slot
    /// `+0x74`): the tutorial camera. `TutorialCameraCenterOnEntity{Tag}` passes the tag and
    /// `ktValueDoubleTrueConstant`; `TutorialCameraSetZoom{Zoom}` an empty tag and `ktZoomParam`
    /// (`GdsActionsLookat.lua`). Recorded for the tutorial camera; nothing moves here.
    pub(super) fn set_tutorial_camera(&mut self, args: &[Arg]) {
        self.staging.tutorial_camera = Some(TutorialCamera {
            center: text_or(args, 0).to_string(),
            value: args.get(1).and_then(Arg::as_f64).unwrap_or(0.0),
        });
    }

    /// `CameraTakePlay{File}` (`CScriptActionSetCurrentTake`, `src: 0x00A20B10 [decomp]`): one
    /// take, immediately — the game-over and dialog camera. No SW script calls it, so the
    /// behaviour is a lead; it is recorded and sampled from the tick it was set. It does not
    /// touch the take list (`SF2-CUT-TRACK`).
    pub(super) fn set_current_take(&mut self, args: &[Arg]) {
        let name = text_or(args, 0);
        if name.is_empty() {
            return;
        }
        let take = self.listed_take(name, "default", "default");
        let now = self.now_seconds();
        self.staging.camera.set_current(take, now);
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The dialog camera's countershot, an Enhancements option (ours, dialog-r44, DIALOG-01-20;
//! round 47: on by default, hard cuts).
//!
//! The original builds one shot when the dialog begins (`DialogStart`, shot builder 0x007E9BA0:
//! the eye over the hero's shoulder, aimed at the talker) and holds it still to the end; the T-001
//! trace shows the eye unchanged over all seven turns of the Captain's dialog. With the option on,
//! the camera cuts to the other side when the speaker changes: while the hero speaks it stands
//! over the NPC's shoulder looking at the hero (the same shot with the two roles swapped). The
//! switch is a hard cut (round 47: the glide is gone — the owner's finding; a 1 s glide reads as
//! the camera drifting, not as a film cut).

use sf_render::math::Vec3;
use std::sync::atomic::{AtomicBool, Ordering};

static COUNTERSHOT: AtomicBool = AtomicBool::new(true);

/// Turn the countershot on or off (the `[Graphic] DialogCamera` setting).
pub fn set_countershot(on: bool) {
    COUNTERSHOT.store(on, Ordering::Relaxed);
}

/// Whether the countershot option is on.
pub fn countershot() -> bool {
    COUNTERSHOT.load(Ordering::Relaxed)
}

/// Which shot the camera wants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Over the hero's shoulder at the talker (the original's only shot).
    Hero,
    /// Over the talker's shoulder at the hero (the countershot).
    Talker,
}

/// A camera pose: the eye and the forward direction.
type Pose = (Vec3, Vec3);

/// The dialog camera's shot state: which side is up and the last pose (for the probe). Round 47:
/// a change of side is a hard cut — the new shot is taken at once, no glide in between.
#[derive(Debug, Default)]
pub struct DialogShots {
    side: Option<Side>,
    last_now: f64,
    last_pose: Option<Pose>,
}

impl DialogShots {
    /// The shot of the last frame: the side asked for and the pose given (for the probe).
    /// `gliding` is always false since the cuts replaced the glide; the probe keeps the field.
    pub fn last(&self) -> Option<(Side, Pose, bool)> {
        Some((self.side?, self.last_pose?, false))
    }

    /// The pose for this frame. `now` is the game time in ticks (with the frame's fraction),
    /// `speaker_is_hero` the speaker of the line on the window (`None` between lines: keep the
    /// side), `original` and `counter` the two shots' poses.
    pub fn pose(
        &mut self,
        now: f64,
        speaker_is_hero: Option<bool>,
        original: Pose,
        counter: Option<Pose>,
    ) -> Pose {
        // A dialog that was not drawn for a while starts afresh.
        if now - self.last_now > 3.0 || now < self.last_now {
            *self = Self::default();
        }
        self.last_now = now;
        let want = match (countershot(), speaker_is_hero, self.side) {
            (false, _, _) => Side::Hero,
            (true, Some(true), _) => Side::Talker,
            (true, Some(false), _) => Side::Hero,
            (true, None, Some(side)) => side,
            (true, None, None) => Side::Hero,
        };
        let target = match (want, counter) {
            (Side::Talker, Some(c)) => c,
            _ => original,
        };
        self.side = Some(want);
        self.last_pose = Some(target);
        target
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pose(x: f32) -> Pose {
        (Vec3::new(x, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0))
    }

    // One test: the switch is process-wide, so two tests would race on it.
    #[test]
    fn the_countershot_cuts_between_the_sides_and_the_still_shot_holds() {
        set_countershot(true);
        let mut s = DialogShots::default();
        assert_eq!(
            s.pose(1.0, Some(false), pose(1.0), Some(pose(9.0))).0.x,
            1.0
        );
        // The hero speaks: the countershot is taken at once — a hard cut, no glide.
        assert_eq!(s.pose(2.0, Some(true), pose(1.0), Some(pose(9.0))).0.x, 9.0);
        // A choice between lines keeps the side (the poses stay within the 3-tick window a
        // dialog that is drawn every frame lives in).
        assert_eq!(s.pose(2.5, None, pose(1.0), Some(pose(9.0))).0.x, 9.0);
        // The NPC's next line cuts straight back.
        assert_eq!(
            s.pose(3.0, Some(false), pose(1.0), Some(pose(9.0))).0.x,
            1.0
        );
        // No mid-frames of a glide anywhere.
        s.pose(3.5, Some(true), pose(1.0), Some(pose(9.0)));
        assert_eq!(s.last().map(|(_, _, g)| g), Some(false), "no glide");
        // With the option off the original's one shot holds whoever speaks.
        set_countershot(false);
        let mut s = DialogShots::default();
        for (i, hero) in [Some(false), Some(true), None, Some(false)]
            .into_iter()
            .enumerate()
        {
            let p = s.pose(i as f64 * 10.0 + 1.0, hero, pose(1.0), Some(pose(9.0)));
            assert_eq!(p.0.x, 1.0);
        }
        set_countershot(true);
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The map's scene outlives its tab.
//!
//! Switching to another tab used to drop the viewport, its renderer and the scene, so coming back
//! rebuilt them — for Greyfell that is seconds of ground textures for nothing. The scene is now
//! kept while another tab is shown, and the tab only decides whether it is *drawn*.
//!
//! This is the bookkeeping that keeps that honest: what the scene was built from (a signature of
//! the map, its view mode and the overlay) and how many times it was built. A test drives a tab
//! switch through [`SceneLife::observe`] and asserts the counter does not move.

/// The lifetime of the viewport's scene across frames.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SceneLife {
    /// What the live scene was built from.
    signature: Option<u64>,
    /// How many times the scene was built since the map was opened.
    builds: u64,
}

impl SceneLife {
    pub fn new() -> Self {
        Self::default()
    }

    /// How many scenes were built since the map was opened (one per map, mode or overlay change).
    pub fn builds(&self) -> u64 {
        self.builds
    }

    /// Whether this frame must build the scene, and the build's count.
    ///
    /// `signature` describes what the scene would be built from, `rebuild_wanted` is the terrain
    /// editor's own request (a stroke that changed the ground's tiles) and `shown` is whether the
    /// Map tab is the one being drawn. A hidden tab asks for nothing and keeps the signature, so
    /// the frame that comes back finds the scene it left.
    pub fn observe(&mut self, signature: u64, rebuild_wanted: bool, shown: bool) -> bool {
        if !shown {
            return false;
        }
        let stale = self.signature != Some(signature);
        if stale || rebuild_wanted || self.signature.is_none() {
            self.signature = Some(signature);
            self.builds = self.builds.saturating_add(1);
            return true;
        }
        false
    }

    /// Forget the scene (the map was closed, or another map was opened).
    pub fn forget(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_switch_back_does_not_build_the_scene_again() {
        let mut life = SceneLife::new();
        let map = 0xABCD;
        assert!(life.observe(map, false, true), "the map opens: one build");
        assert!(
            !life.observe(map, false, true),
            "a still frame builds nothing"
        );
        // Data tab, then back to Map: the scene is kept, not rebuilt.
        for _ in 0..3 {
            assert!(
                !life.observe(map, false, false),
                "a hidden tab builds nothing"
            );
        }
        assert!(!life.observe(map, false, true), "coming back is free");
        assert_eq!(life.builds(), 1, "the scene was built exactly once");
    }

    #[test]
    fn a_new_map_a_mode_change_and_a_ground_stroke_ask_for_a_build() {
        let mut life = SceneLife::new();
        assert!(life.observe(1, false, true));
        assert!(life.observe(2, false, true), "another map");
        assert!(
            life.observe(2, true, true),
            "the editor asked (tiles changed)"
        );
        assert_eq!(life.builds(), 3);
        // A request made while the tab is hidden is not acted on there: the scene is not drawn
        // and nothing asks for it, so it stays as it was.
        assert!(!life.observe(2, true, false));
        assert_eq!(life.builds(), 3);
        life.forget();
        assert_eq!(life.builds(), 0);
        assert!(life.observe(2, false, true), "a reopened map builds again");
    }

    #[test]
    fn the_signature_is_the_one_the_live_scene_was_built_from() {
        let mut life = SceneLife::new();
        assert!(
            !life.observe(7, false, false),
            "nothing to build while hidden"
        );
        assert!(life.observe(7, false, true), "the first shown frame builds");
        assert!(!life.observe(9, false, false), "a hidden tab keeps it");
        assert!(life.observe(9, false, true), "a different signature builds");
        assert_eq!(life.builds(), 2);
    }
}

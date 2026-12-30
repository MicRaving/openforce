// SPDX-License-Identifier: GPL-3.0-or-later
//! The "Dynamic buildings" row of the Graphics page (ours, DESTRUCT-01): how a building goes up
//! and how it falls. Ticked (**the default**, owner 2026-12-25) it is put together part by part
//! while workers build it (`sf_render::buildup`) and breaks into its own parts when it falls
//! (`sf_render::collapse`); unticked it rises from the ground and sinks into it, the engine's own
//! look (0x0089D5D0, RTS-01-22). A drawing choice only: the sim, the saves and the replays never
//! read it, and it applies at once.
//!
//! The key is the destruction row's of round 59, so a choice made before the two rows became one
//! stays. `Graphic.BuildInParts` of a development build is read by nothing.

use crate::options::{Honour, Kind, Settings, Spec};

/// The row's label id (ours; the engine's UI-2 table has no string for it).
pub const LABEL: u16 = 0xF0E6;
/// The label's text.
pub const TEXT: &str = "Dynamic buildings";
/// The tooltip: both looks.
pub const TIP: &str = "On: buildings are put together part by part while they are built, and break into debris when they fall. Off: they rise from the ground and sink into it, as in the original.";
/// The settings key: `[Graphic] BuildingCollapse`.
pub const KEY: (&str, &str) = ("Graphic", "BuildingCollapse");

/// The row: the Graphics page, slot 15.
pub const SPEC: Spec = Spec {
    mode: 1,
    row: 15,
    section: KEY.0,
    key: KEY.1,
    label: LABEL,
    tip: 0,
    kind: Kind::Check,
    default: 1,
    honour: Honour::Now,
};

/// Whether the settings ask for buildings in parts.
pub fn enabled(settings: &Settings) -> bool {
    settings.int(KEY.0, KEY.1, SPEC.default) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_by_default_and_an_older_files_choice_stays() {
        assert!(enabled(&Settings::defaults()));
        assert!(!enabled(&Settings::from_text(
            "Graphic.BuildingCollapse = 0"
        )));
        // The key of the development builds changes nothing.
        let old = "Graphic.BuildInParts = 0";
        assert!(enabled(&Settings::from_text(old)));
    }
}

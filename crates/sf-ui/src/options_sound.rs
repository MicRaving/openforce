// SPDX-License-Identifier: GPL-3.0-or-later
//! The `Varied sounds` row of the General page (ours, SOUND-01-47..-52): steps by ground, layered
//! house sounds, cries for silent animals, flock calls, a slight pitch change of short repeating
//! noises, and no fight track twice in a row. **On by default.** What is heard only - the sim
//! never reads it - applied at once.

use crate::options::{Honour, Kind, Spec};

/// The row's label id (ours; the engine's UI-2 table has no string for it).
pub const LABEL_VARIETY: u16 = 0xF2C8;
/// The label's text.
pub const TEXT: &str = "Varied sounds";
/// The row's tooltip.
pub const TIP: &str =
    "Steps sound like the ground, and collapses, fires, animals and blows vary more.";
/// The settings key: `[Sound] Variety`.
pub const KEY: (&str, &str) = ("Sound", "Variety");

/// The row: the General page (mode 0), its last free slot, under the volumes.
pub const SPEC: Spec = Spec {
    mode: 0,
    row: 15,
    section: KEY.0,
    key: KEY.1,
    label: LABEL_VARIETY,
    tip: 0,
    kind: Kind::Check,
    default: 1,
    honour: Honour::Now,
};

/// Whether the settings ask for the varied sounds.
pub fn enabled(settings: &crate::options::Settings) -> bool {
    settings.int(KEY.0, KEY.1, SPEC.default) != 0
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::options::{Settings, SPECS};

    #[test]
    fn the_varied_sounds_row_ships_on_in_a_slot_of_its_own() {
        let on_page = SPECS.iter().filter(|s| s.mode == 0 && s.row == SPEC.row);
        assert_eq!(on_page.count(), 1);
        let mut settings = Settings::defaults();
        assert!(enabled(&settings));
        settings.set(KEY.0, KEY.1, 0);
        let text = settings.to_text();
        assert!(!enabled(&Settings::from_text(&text)), "{text}");
    }
}

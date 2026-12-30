// SPDX-License-Identifier: GPL-3.0-or-later
//! The `Birds` row of the Graphics page (restored content, BIRDS-01-10): the cut bird of the
//! original (`figure_animal_bird`, unit 347) flies in flocks over the map (`sf_render::birds`).
//! **Off by default**: the engine never flew them (no figure library row, no placement, no flight
//! code). A drawing choice only - the sim never reads it - applied at once and saved with the
//! other options (`[Graphic] Birds`).

use crate::options::{Honour, Kind, Spec, GFX_FOOT_ROW};

/// The row's label id (ours; the engine's UI-2 table has no string for it).
pub const LABEL_BIRDS: u16 = 0xF2C4;
/// The label's text.
pub const TEXT: &str = "Birds in the sky (restored)";
/// The settings key: `[Graphic] Birds`.
pub const KEY: (&str, &str) = ("Graphic", "Birds");

/// The row: the Graphics page (mode 1, owner 2026-12-21), its foot slot 24 - a checkbox under the
/// second column's last checkbox (the page's three columns of eight are full).
pub const SPEC: Spec = Spec {
    mode: 1,
    row: GFX_FOOT_ROW as u8,
    section: KEY.0,
    key: KEY.1,
    label: LABEL_BIRDS,
    tip: 0,
    kind: Kind::Check,
    default: 0,
    honour: Honour::Now,
};

/// Whether the settings ask for the birds.
pub fn enabled(settings: &crate::options::Settings) -> bool {
    settings.int(KEY.0, KEY.1, SPEC.default) != 0
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::options::{label_rect_for, row_rect_for, row_rect_in, Settings, SPECS};

    #[test]
    fn the_birds_row_ships_off_and_is_saved_with_the_options() {
        assert_eq!(SPEC.default, 0, "the engine never flew them");
        assert!(SPECS
            .iter()
            .any(|s| s.key == "Birds" && s.section == "Graphic" && s.mode == 1 && s.row == 24));
        let defaults = Settings::defaults();
        assert!(!enabled(&defaults));
        let mut on = Settings::defaults();
        on.set(KEY.0, KEY.1, 1);
        assert!(enabled(&on));
        let text = on.to_text();
        assert!(text.contains("Graphic.Birds = 1"), "{text}");
        let back = Settings::from_text(&text);
        assert!(enabled(&back), "read back from the saved file");
        assert!(!enabled(&Settings::from_text("Graphic.Birds = 0\n")));
    }

    /// The foot slot stands under the second column's last checkbox (row 15), clear of it and of
    /// the tab buttons (y 521), with its label right of the box inside the panel.
    #[test]
    fn the_birds_checkbox_sits_at_the_foot_of_the_second_column() {
        let above = row_rect_for(1, 15, Kind::Check);
        let own = row_rect_for(1, 24, Kind::Check);
        assert_eq!(own.0, above.0, "the second column");
        assert!(
            own.1 >= above.1 + above.3 as i32 + 4,
            "{own:?} below {above:?}"
        );
        assert!(
            own.1 + own.3 as i32 <= 521,
            "clear of the tab buttons: {own:?}"
        );
        let label = label_rect_for(1, 24, Kind::Check);
        assert!(label.0 > own.0 + own.2 as i32 && label.1 == own.1);
        assert!(
            label.0 + label.2 as i32 <= row_rect_in(1, 16).0,
            "short of the third column"
        );
    }
}

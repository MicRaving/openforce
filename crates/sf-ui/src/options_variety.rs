// SPDX-License-Identifier: GPL-3.0-or-later
//! The `FigureVariety` row of the Graphics page (ours, IMPROVE-C2): figures of one unit differ a
//! little in size and, without a side's colour, in shade and wear (`sf_render::figure_look`), many
//! units have a second way to fall and a talking troll gestures (`sf_render::carried_clip`).
//! **Off by default**: the original draws every figure of a unit alike. A drawing choice only - the sim never reads it - applied at once.

use crate::options::{Honour, Kind, Spec, GFX_FOOT_ROW};

/// The row's label id (ours; the engine's UI-2 table has no string for it).
pub const LABEL_VARIETY: u16 = 0xF2C9;
/// The label's text.
pub const TEXT: &str = "More varied figures";
/// The row's tooltip.
pub const TIP: &str = "Figures of one kind differ a little in size, monsters and creatures also in shade and wear; many units have a second way to fall, and trolls gesture when they talk.";
/// The settings key: `[Graphic] FigureVariety`.
pub const KEY: (&str, &str) = ("Graphic", "FigureVariety");

/// The row: the Graphics page (mode 1), the foot slot under the first column (26), beside the
/// birds' (24) and the ground traces' (25).
pub const SPEC: Spec = Spec {
    mode: 1,
    row: GFX_FOOT_ROW as u8 + 2,
    section: KEY.0,
    key: KEY.1,
    label: LABEL_VARIETY,
    tip: 0,
    kind: Kind::Check,
    default: 0,
    honour: Honour::Now,
};

/// Whether the settings ask for varied figures.
pub fn enabled(settings: &crate::options::Settings) -> bool {
    settings.int(KEY.0, KEY.1, SPEC.default) != 0
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::options::{label_rect_for, row_rect_for, Settings, SPECS};

    #[test]
    fn the_variety_row_ships_off_and_is_saved_with_the_options() {
        assert!(!enabled(&Settings::defaults()));
        let mut on = Settings::defaults();
        on.set(KEY.0, KEY.1, 1);
        assert!(enabled(&Settings::from_text(&on.to_text())));
        assert_eq!(SPECS.iter().filter(|s| s.key == KEY.1).count(), 1);
    }

    /// Under the first column's last row, clear of it, of the birds' row and of the tab buttons
    /// (y 521). That the label fits is `every_graphics_label_fits_its_slot_in_every_language`'s.
    #[test]
    fn the_variety_checkbox_sits_at_the_foot_of_the_first_column() {
        assert!(SPECS
            .iter()
            .any(|s| s.key == KEY.1 && s.mode == 1 && s.row == 26));
        let above = row_rect_for(1, 7, Kind::Check);
        let birds = row_rect_for(1, 24, Kind::Check);
        let own = row_rect_for(1, 26, Kind::Check);
        assert_eq!((own.0, own.1), (above.0, birds.1));
        assert!(own.1 >= above.1 + above.3 as i32 + 4, "{own:?} {above:?}");
        assert!(own.1 + own.3 as i32 <= 521, "{own:?}");
        let label = label_rect_for(1, 26, Kind::Check);
        assert!(label.0 > own.0 + own.2 as i32);
        assert!(label.0 + label.2 as i32 <= birds.0);
    }
}

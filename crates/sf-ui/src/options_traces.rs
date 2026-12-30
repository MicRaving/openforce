// SPDX-License-Identifier: GPL-3.0-or-later
//! The `GroundTraces` row of the Graphics page (ours, TRACES-01-9): footprints, scorch marks and
//! blood on the ground (`sf_render::ground_marks`). **Off by default** until the owner has judged
//! them live: the original leaves nothing on the ground. A drawing choice only, applied at once
//! and saved with the other options (`[Graphic] GroundTraces`).

use crate::options::{Honour, Kind, Spec, GFX_FOOT_ROW};

/// The row's label id (ours; the engine's UI-2 table has no string for it).
pub const LABEL_TRACES: u16 = 0xF2C7;
/// The label's text.
pub const TEXT: &str = "Traces on the ground";
/// The settings key: `[Graphic] GroundTraces`.
pub const KEY: (&str, &str) = ("Graphic", "GroundTraces");

/// The row: a checkbox at the foot of the Graphics page's third column (slot 25).
pub const SPEC: Spec = Spec {
    mode: 1,
    row: GFX_FOOT_ROW as u8 + 1,
    section: KEY.0,
    key: KEY.1,
    label: LABEL_TRACES,
    tip: 0,
    kind: Kind::Check,
    default: 0,
    honour: Honour::Now,
};

/// Whether the settings ask for the traces.
pub fn enabled(settings: &crate::options::Settings) -> bool {
    settings.int(KEY.0, KEY.1, SPEC.default) != 0
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::options::{label_rect_for, row_rect_for, Settings, PANEL_SIZE, SPECS};

    #[test]
    fn the_traces_row_ships_off_and_is_saved_with_the_options() {
        assert!(SPECS
            .iter()
            .any(|s| s.key == KEY.1 && s.mode == 1 && s.row == 25));
        let mut s = Settings::defaults();
        assert!(!enabled(&s));
        s.set(KEY.0, KEY.1, 1);
        let text = s.to_text();
        assert!(text.contains("Graphic.GroundTraces = 1"), "{text}");
        assert!(enabled(&Settings::from_text(&text)));
    }

    /// Under the third column's last row, clear of it, of the birds' row and of the tab buttons
    /// (y 521), its label inside the panel.
    #[test]
    fn the_traces_checkbox_sits_at_the_foot_of_the_third_column() {
        let above = row_rect_for(1, 23, Kind::Check);
        let birds = row_rect_for(1, 24, Kind::Check);
        let own = row_rect_for(1, 25, Kind::Check);
        assert_eq!((own.0, own.1), (above.0, birds.1));
        assert!(own.1 >= above.1 + above.3 as i32 + 4, "{own:?} {above:?}");
        assert!(own.1 + own.3 as i32 <= 521, "{own:?}");
        let label = label_rect_for(1, 25, Kind::Check);
        assert!(label.0 > own.0 + own.2 as i32);
        assert!(label.0 + label.2 as i32 <= PANEL_SIZE.0 as i32);
        let birds_label = label_rect_for(1, 24, Kind::Check);
        assert!(birds_label.0 + birds_label.2 as i32 <= own.0);
    }
}

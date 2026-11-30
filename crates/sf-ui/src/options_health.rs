// SPDX-License-Identifier: GPL-3.0-or-later
//! The `health_bars` row of the options dialog (ours, UI-01-43 / INPUT-01): when a figure's health
//! bar is drawn over its head. Four levels, exact to the original's own rule for the fourth:
//!
//! * `Always` - every figure the player can see;
//! * `When hurt` - a figure whose life is below its maximum;
//! * `On key` - while the reveal key is held (default Alt; a binding in the key map, so it can be
//!   rebound on the Controls page);
//! * `Never`.
//!
//! The original's default is `On key` with the **Alt** key: the select tool's health-bar behaviour
//! (`CUiMouseBehaviourHealthbarOnly`, ctor 0x00A385F0) accepts only a figure whose owner is not the
//! local player (`0x00A3B220`: the kind byte is 1 and the owner differs), and the select tool's
//! per-frame pass (0x00A3F050) tests the cursor event's modifier word against `0x30` - the two Alt
//! bits of `kMnu_kmALT|kMnu_kmALT_R` (INPUT-02-02) - before it lets a behaviour look at all. So the
//! bars of other players' figures appear while Alt is held. OpenForce had no such switch before
//! this row: it showed a bar on every selected figure, on the hovered figure and for a few seconds
//! on every figure in a fight. That is kept as the default (`When hurt`), so the row changes
//! nothing until the player picks a level (the brief: keep today's behaviour unless the original's
//! default is known).
//!
//! A drawing choice only: the sim never reads it, and it applies at once.

use crate::options::{Honour, Kind, List, Spec};

/// The row's label id (ours; the engine's UI-2 table has no string for it).
pub const LABEL_HEALTH_BARS: u16 = 0xF0AA;
/// The label's text.
pub const TEXT: &str = "Health bars";
/// The settings key: `[Graphic] HealthBars`.
pub const KEY: (&str, &str) = ("Graphic", "HealthBars");

/// The levels, in the drop-down's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum HealthBars {
    Always,
    /// The default: today's rule (selected, hovered, and a figure in a fight).
    #[default]
    WhenHurt,
    OnKey,
    Never,
}

impl HealthBars {
    /// The level of the setting's value (out of range: the default).
    pub fn from_value(value: i32) -> HealthBars {
        match value {
            0 => HealthBars::Always,
            2 => HealthBars::OnKey,
            3 => HealthBars::Never,
            _ => HealthBars::WhenHurt,
        }
    }

    /// The value the setting stores.
    pub fn value(self) -> i32 {
        match self {
            HealthBars::Always => 0,
            HealthBars::WhenHurt => 1,
            HealthBars::OnKey => 2,
            HealthBars::Never => 3,
        }
    }

    /// The level's name (the scenario probes and the settings file's comment).
    pub fn name(self) -> &'static str {
        match self {
            HealthBars::Always => "always",
            HealthBars::WhenHurt => "when_hurt",
            HealthBars::OnKey => "on_key",
            HealthBars::Never => "never",
        }
    }
}

/// The row: the Interface page (mode 0), row 0.
pub const SPEC: Spec = Spec {
    mode: 0,
    row: 0,
    section: KEY.0,
    key: KEY.1,
    label: LABEL_HEALTH_BARS,
    tip: 0,
    kind: Kind::Choice(List::HealthLevel),
    default: 1,
    honour: Honour::Now,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_levels_round_trip() {
        for level in [
            HealthBars::Always,
            HealthBars::WhenHurt,
            HealthBars::OnKey,
            HealthBars::Never,
        ] {
            assert_eq!(HealthBars::from_value(level.value()), level);
        }
        assert_eq!(HealthBars::from_value(99), HealthBars::default());
        assert_eq!(HealthBars::default(), HealthBars::WhenHurt);
        assert_eq!(SPEC.default, HealthBars::default().value());
    }
}

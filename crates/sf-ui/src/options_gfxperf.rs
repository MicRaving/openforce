// SPDX-License-Identifier: GPL-3.0-or-later
//! The two cost rows of the Enhancements page (ours, perf-gpu-r61, PERF-01-GPU-61): the
//! anisotropic filtering and the half-size water reflections. Both default to today's look
//! (anisotropic 8x, a full-size mirror); a lower anisotropy or a half-size mirror trade picture
//! sharpness for GPU time at 4K. They act from the next map or start (the samplers and the
//! mirror target are made then).

use crate::options::{Honour, Kind, List, Spec};

/// The anisotropy row's label id (ours).
pub const LABEL_ANISOTROPY: u16 = 0xF0BD;
/// The anisotropy row's text.
pub const TEXT_ANISOTROPY: &str = "Anisotropic filtering";
/// The half-size reflections row's label id (ours).
pub const LABEL_MIRROR_HALF: u16 = 0xF0BE;
/// The half-size reflections row's text.
pub const TEXT_MIRROR_HALF: &str = "Half-size water reflections";

/// The choice of the anisotropy row (the engine's filtering list: bilinear, trilinear,
/// anisotropic 2x, 4x, 8x) the owner's default since r70 is 4x (index 3; it was 8x).
pub const ANISOTROPY_DEFAULT: i32 = 3;

/// The anisotropy a stored choice stands for: bilinear and trilinear take 1 (none), the rest
/// 2, 4 and 8.
pub fn anisotropy_of(choice: i32) -> u16 {
    match choice {
        i32::MIN..=1 => 1,
        2 => 2,
        3 => 4,
        _ => 8,
    }
}

/// The anisotropy row: the Enhancements page (mode 6), row 8, in the page's second column.
pub const ANISOTROPY: Spec = Spec {
    mode: 6,
    row: 8,
    section: "Graphic",
    key: "Anisotropy",
    label: LABEL_ANISOTROPY,
    tip: 0,
    kind: Kind::Choice(List::Filtering),
    default: ANISOTROPY_DEFAULT,
    honour: Honour::NextStart,
};

/// The half-size reflections row: the Enhancements page (mode 6), row 9.
pub const MIRROR_HALF: Spec = Spec {
    mode: 6,
    row: 9,
    section: "Graphic",
    key: "MirrorHalf",
    label: LABEL_MIRROR_HALF,
    tip: 0,
    kind: Kind::Choice(List::OffOn),
    default: 0,
    honour: Honour::NextStart,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_todays_look() {
        assert_eq!(anisotropy_of(ANISOTROPY_DEFAULT), 4);
        assert_eq!(MIRROR_HALF.default, 0);
        assert_eq!(anisotropy_of(0), 1);
        assert_eq!(anisotropy_of(2), 2);
        assert_eq!(anisotropy_of(3), 4);
    }
}

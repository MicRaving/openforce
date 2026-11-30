// SPDX-License-Identifier: GPL-3.0-or-later
//! The eyelids' paint (FACE-02-13, FACE-02-14). Everything here is **ours**.
//!
//! The game paints the eye onto the face: iris, white, lashes and often a dark socket shadow up
//! to the brow. A modelled lid that closes over the eyeball shows the skin it is baked from; baked
//! from the host by projection, the retracted lid carried the painted eye and the brow paint down
//! over the closed eye. So the lids are **lid skin**, never projected paint:
//!
//! - a texel's *lidness* is how far the blink carries its surface, as a share of the eye
//!   opening's width: fully lid from [`LID_FULL`], nothing below [`LID_START`]; from
//!   [`LID_PURE`] a texel holds no host paint at all;
//! - the lower lid is lid on its margin only ([`lower_margin`]);
//! - a painted eye-white beside the modelled eye is found by [`white_amount`].
//!
//! The lid skin itself (its colour, mask and shading) is [`crate::lidblend`]'s.

/// Lidness from the motion of a texel under the blink, in eye-opening widths (ours: the
/// crease moves ~0.03 widths at a blink, the margin ~0.3).
pub const LID_START: f32 = 0.02;
pub const LID_FULL: f32 = 0.09;
/// From this lidness up a texel is lid skin alone, no host paint at all (ours).
pub const LID_PURE: f32 = 0.3;

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lum(c: [f32; 3]) -> f32 {
    0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
}

/// How much of a texel is lid, from its largest motion under the blink (`motion`, in eye
/// opening widths).
pub fn lidness(motion: f32) -> f32 {
    smoothstep(LID_START, LID_FULL, motion)
}

/// Whether `raw` paint near an eye is a painted eye-white rather than skin (the hard form of
/// [`white_amount`]). Painted eyes are often wider than the modelled opening; their white at
/// the corners must not stay on the skin. A pale, grey-skinned head is left alone.
pub fn painted_white(raw: [f32; 3], cheek: [f32; 3]) -> bool {
    white_amount(raw, cheek) > 0.5
}

/// How much of `raw` is painted eye-white, 0..1: from 65 to 90 % of the cheek's brightness,
/// from 80 down to 35 % of its saturation, and under 0.3 (ours), so the blurred rim of a
/// painted white goes with it.
pub fn white_amount(raw: [f32; 3], cheek: [f32; 3]) -> f32 {
    let saturation = |c: [f32; 3]| {
        let max = c[0].max(c[1]).max(c[2]);
        let min = c[0].min(c[1]).min(c[2]);
        if max > 1e-4 {
            (max - min) / max
        } else {
            0.0
        }
    };
    let s = saturation(raw);
    let cheek_s = saturation(cheek).max(1e-4);
    let grey = (1.0 - smoothstep(0.35, 0.8, s / cheek_s)) * (1.0 - smoothstep(0.2, 0.3, s));
    let bright = smoothstep(0.65, 0.9, lum(raw) / lum(cheek).max(1e-4));
    grey * bright
}

/// How much of the lower lid at `ring` (rings from the eye opening's inner edge) is lid skin
/// (ours): its margin, rings 0-2 wholly, none from ring 5. The lower lid rises a little with a
/// blink but never covers the eye.
pub fn lower_margin(ring: f32) -> f32 {
    1.0 - smoothstep(2.0, 5.0, ring)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grey_white_brighter_than_the_cheek_is_painted_eye_white_and_skin_is_not() {
        let cheek = [0.62, 0.48, 0.4];
        assert!(painted_white([0.85, 0.83, 0.8], cheek));
        assert!(!painted_white([0.9, 0.62, 0.45], cheek)); // a warm skin highlight
        assert!(!painted_white([0.4, 0.39, 0.38], cheek)); // grey but dark (a shadow)
                                                           // A pale grey elf: its skin is as grey as a white.
        assert!(!painted_white([0.8, 0.78, 0.75], [0.7, 0.68, 0.66]));
    }

    #[test]
    fn the_lidness_ramps_from_the_crease_to_the_margin() {
        assert_eq!(lidness(0.01), 0.0);
        assert_eq!(lidness(0.2), 1.0);
        assert!(lidness(0.05) > 0.0 && lidness(0.05) < 1.0);
        assert_eq!(lower_margin(1.0), 1.0);
        assert_eq!(lower_margin(6.0), 0.0);
    }
}

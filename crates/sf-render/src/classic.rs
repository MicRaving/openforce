// SPDX-License-Identifier: GPL-3.0-or-later
//! The "Classic graphics" switches (lane classic-r39, the owner's C8-C10): the water, the sky and
//! the light each drawn either the new way (ours, the default) or the **original** way, which
//! reproduces what a player of the stock v1.66 sees (ShadowType 2, Filtering 4, no MSAA) from the
//! rules read out of the executable's own D3D9 shaders and pass set-ups
//! (`docs/spec/RENDER-08-CLASSIC.md`).
//!
//! The switches are presentation only: the sim never reads them. One process holds one set; the
//! options' video page changes it at once (`Graphic.ClassicWater`, `ClassicSky`,
//! `ClassicLighting`), and `OPENFORCE_CLASSIC` (a comma list of `water`, `sky`, `light`, or
//! `all`) picks the first set for a run that never opens the options (captures, previews).

use std::sync::atomic::{AtomicU8, Ordering};

/// Which parts draw the original's rules.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClassicLook {
    /// C8: the original's water (the ocean's ps_1_1 shading, the lakes' bump-environment pass).
    pub water: bool,
    /// C9: the original's sky (the dome's vertex shader, its billboards and cloud layer).
    pub sky: bool,
    /// C10: the original's light (MODULATE2X objects, no shadow on objects, no night dimmer).
    pub light: bool,
}

impl ClassicLook {
    /// Every part the original way.
    pub const ORIGINAL: ClassicLook = ClassicLook {
        water: true,
        sky: true,
        light: true,
    };

    fn bits(self) -> u8 {
        u8::from(self.water) | (u8::from(self.sky) << 1) | (u8::from(self.light) << 2)
    }

    fn from_bits(bits: u8) -> ClassicLook {
        ClassicLook {
            water: bits & 1 != 0,
            sky: bits & 2 != 0,
            light: bits & 4 != 0,
        }
    }

    /// Parse `OPENFORCE_CLASSIC`'s words (`water`, `sky`, `light`/`lighting`, `all`); unknown
    /// words are ignored.
    pub fn parse(value: &str) -> ClassicLook {
        let mut look = ClassicLook::default();
        for word in value.split([',', ' ', ';']) {
            match word.trim().to_ascii_lowercase().as_str() {
                "water" => look.water = true,
                "sky" => look.sky = true,
                "light" | "lighting" => look.light = true,
                "all" | "original" => look = ClassicLook::ORIGINAL,
                _ => {}
            }
        }
        look
    }
}

/// Bit 7 set: chosen; bits 0..2 the parts.
static LOOK: AtomicU8 = AtomicU8::new(0);
const CHOSEN: u8 = 0x80;

/// Select the parts drawn the original way (the options' seam).
pub fn set_classic(look: ClassicLook) {
    LOOK.store(CHOSEN | look.bits(), Ordering::Relaxed);
}

/// The parts drawn the original way: the last [`set_classic`], else `OPENFORCE_CLASSIC`, else
/// none (the new look is the default).
pub fn classic() -> ClassicLook {
    let bits = LOOK.load(Ordering::Relaxed);
    if bits & CHOSEN != 0 {
        return ClassicLook::from_bits(bits);
    }
    let look = std::env::var("OPENFORCE_CLASSIC")
        .map(|v| ClassicLook::parse(&v))
        .unwrap_or_default();
    set_classic(look);
    look
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_pick_the_parts() {
        assert_eq!(ClassicLook::parse(""), ClassicLook::default());
        let l = ClassicLook::parse("water, light");
        assert!(l.water && l.light && !l.sky);
        assert_eq!(ClassicLook::parse("all"), ClassicLook::ORIGINAL);
        assert_eq!(
            ClassicLook::parse("Sky"),
            ClassicLook {
                sky: true,
                ..Default::default()
            }
        );
    }

    #[test]
    fn the_bits_round_trip() {
        for bits in 0..8u8 {
            assert_eq!(ClassicLook::from_bits(bits).bits(), bits);
        }
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The Sound page's `Channels` and `SpeakerType` rows, and what the engine does with them
//! (`docs/spec/SOUND-01.md` SOUND-01-14).
//!
//! `src: 0x005BBDD0` (the sound main ctor `Eng_Sound_CSndMain_Ctor`), `0x00954930` (the Miles
//! bring-up `Eng_figure_near_...`) and `0x005BEFF0` (`Eng_Audio_AudioScriptControl`, the
//! re-read the `RereadConfig` Lua method drives).
//!
//! Both keys are read from the `Sound` section of the engine's `config.lua` (the shipped file's
//! order is `SpeakerType` then `Channels`):
//!
//! * **`Channels`** (0 Low, 1 Normal, 2 High) is the number of simultaneously playing **3D**
//!   voices the engine allocates: `1 -> 0x10 (16)`, `2 -> 0x18 (24)`, anything else `-> 8`
//!   (`0x005BBDD0`, `0x005BEFF0`). `0x00954930` allocates exactly that many 3D sample handles,
//!   additionally capped by the 3D provider's own "Maximum supported samples". A change is
//!   noticed by comparing the wanted count with the live one and **re-initialising the whole
//!   sound system** (`0x005BEFF0`).
//! * **`SpeakerType`** is clamped to `0..5` and passed to the 3D provider unchanged
//!   (`AIL_set_3D_speaker_type`); `0` means "leave the provider's default" and the call is skipped
//!   (`0x00954930`: the call runs only when the requested speaker type is non-zero). The dialog
//!   offers four entries (`SndTracks.lua`'s labels, `sf_ui`'s `List::Speakers`): 0 two speakers,
//!   1 headphones, 2 surround, 3 four speakers. The per-speaker panning itself is Miles' model and
//!   is **not recovered** (`docs/PARITY.md` §4); what this port can honour is the output channel
//!   layout the setting asks for.

/// The `Channels` setting: how many 3D voices play at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channels {
    /// `Channels = 0`: 8 3D voices.
    Low,
    /// `Channels = 1` (the shipped default): 16 3D voices.
    Normal,
    /// `Channels = 2`: 24 3D voices.
    High,
}

impl Channels {
    /// The engine's read (`0x005BBDD0` / `0x005BEFF0`): `1 -> Normal(16)`, `2 -> High(24)`, every
    /// other value (including the low `0`) `-> Low(8)`.
    pub const fn from_value(v: i32) -> Self {
        match v {
            1 => Channels::Normal,
            2 => Channels::High,
            _ => Channels::Low,
        }
    }

    /// The number of simultaneously playing 3D voices for this setting
    /// (`0x005BBDD0`: `1 -> 0x10`, `2 -> 0x18`, else `8`).
    pub const fn voices(self) -> usize {
        match self {
            Channels::Low => 8,
            Channels::Normal => 16,
            Channels::High => 24,
        }
    }

    /// The drop-down label the script ships (`List::Channels`).
    pub const fn label(self) -> &'static str {
        match self {
            Channels::Low => "Low",
            Channels::Normal => "Normal",
            Channels::High => "High",
        }
    }

    /// The value stored back in the settings file (the row's index).
    pub const fn value(self) -> i32 {
        match self {
            Channels::Low => 0,
            Channels::Normal => 1,
            Channels::High => 2,
        }
    }
}

/// The `SpeakerType` setting: the output layout the 3D provider is told. The four values the
/// dialog offers, in its order (`List::Speakers`): 0 two speakers, 1 headphones, 2 surround,
/// 3 four speakers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeakerType {
    /// `SpeakerType = 0`: two speakers (the engine then leaves the provider's default).
    TwoSpeakers,
    /// `SpeakerType = 1`: headphones.
    Headphones,
    /// `SpeakerType = 2`: surround (5.1).
    Surround,
    /// `SpeakerType = 3`: four speakers (quad).
    FourSpeakers,
}

impl SpeakerType {
    /// The engine reads the key, clamps it to `0..5` and passes it on (`0x005BEFF0`). The dialog
    /// offers `0..3`; the engine's `4`/`5` (5.1/7.1, not in the dialog) map to the widest layout
    /// this port renders.
    pub const fn from_value(v: i32) -> Self {
        match v {
            1 => SpeakerType::Headphones,
            2 | 4 | 5 => SpeakerType::Surround,
            3 => SpeakerType::FourSpeakers,
            _ => SpeakerType::TwoSpeakers,
        }
    }

    /// The channels the layout wants (`SpeakerType` in the dialog names them).
    pub const fn channels(self) -> u16 {
        match self {
            SpeakerType::TwoSpeakers | SpeakerType::Headphones => 2,
            SpeakerType::FourSpeakers => 4,
            SpeakerType::Surround => 6,
        }
    }

    /// The drop-down label (`List::Speakers`).
    pub const fn label(self) -> &'static str {
        match self {
            SpeakerType::TwoSpeakers => "2 speakers",
            SpeakerType::Headphones => "Headphones",
            SpeakerType::Surround => "Surround",
            SpeakerType::FourSpeakers => "4 speakers",
        }
    }

    /// The value stored back in the settings file (the row's index).
    pub const fn value(self) -> i32 {
        match self {
            SpeakerType::TwoSpeakers => 0,
            SpeakerType::Headphones => 1,
            SpeakerType::Surround => 2,
            SpeakerType::FourSpeakers => 3,
        }
    }

    /// The per-channel gains of the `(left, right)` stereo pair for this layout, front first.
    /// `None` marks a channel the layout leaves silent (the LFE).
    ///
    /// `SpeakerType`'s per-speaker panning is Miles' and not recovered, so this is the layout's
    /// **distribution** (ours): four speakers mirror the front pair at the rear, surround puts the
    /// mid in the centre, the same pair at the rear and leaves the LFE silent.
    pub fn distribute(self, left: f32, right: f32) -> [Option<f32>; 6] {
        let mid = (left + right) * 0.5;
        match self {
            SpeakerType::TwoSpeakers | SpeakerType::Headphones => {
                [Some(left), Some(right), None, None, None, None]
            }
            SpeakerType::FourSpeakers => {
                [Some(left), Some(right), Some(left), Some(right), None, None]
            }
            SpeakerType::Surround => [
                Some(left),
                Some(right),
                Some(mid),
                None,
                Some(left),
                Some(right),
            ],
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_channels_row_picks_the_engines_voice_counts() {
        // 0x005BBDD0: 1 -> 0x10, 2 -> 0x18, else 8.
        assert_eq!(Channels::from_value(0).voices(), 8);
        assert_eq!(Channels::from_value(1).voices(), 16);
        assert_eq!(Channels::from_value(2).voices(), 24);
        assert_eq!(
            Channels::from_value(7).voices(),
            8,
            "an out-of-range value is Low"
        );
        assert_eq!(Channels::from_value(1), Channels::Normal);
    }

    #[test]
    fn the_speaker_row_picks_its_layout() {
        assert_eq!(SpeakerType::from_value(0), SpeakerType::TwoSpeakers);
        assert_eq!(SpeakerType::from_value(1), SpeakerType::Headphones);
        assert_eq!(SpeakerType::from_value(2), SpeakerType::Surround);
        assert_eq!(SpeakerType::from_value(3), SpeakerType::FourSpeakers);
        assert_eq!(SpeakerType::from_value(2).channels(), 6);
        assert_eq!(SpeakerType::from_value(3).channels(), 4);
        assert_eq!(SpeakerType::from_value(1).channels(), 2);
    }

    #[test]
    fn the_layout_distributes_the_stereo_pair() {
        let two = SpeakerType::TwoSpeakers.distribute(1.0, 0.5);
        assert_eq!(two[0], Some(1.0));
        assert_eq!(two[1], Some(0.5));
        assert_eq!(two[2], None);
        let quad = SpeakerType::FourSpeakers.distribute(1.0, 0.5);
        assert_eq!(quad[2], Some(1.0), "the rear mirrors the front");
        let six = SpeakerType::Surround.distribute(1.0, 0.5);
        assert_eq!(six[2], Some(0.75), "the centre is the mid");
        assert_eq!(six[3], None, "the LFE is silent");
        assert_eq!(six[4], Some(1.0));
    }
}

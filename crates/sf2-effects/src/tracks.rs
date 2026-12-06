// SPDX-License-Identifier: GPL-3.0-or-later
//! The track vocabulary: the 64 types the loader registers, in its own index order.
//!
//! The names are not a guess. `src: 0x00930170 [decomp]` builds the table by pushing, per track
//! type, a name, an evaluation type (`Transform` for a vector, `Shape` for a scalar), any enum
//! labels (`disable`/`add soft`/`blend`/`multiply`/`subtract` for the blend modes, `Foreward` …
//! `SmoothFadeOut` for the playback mode, `repeat`/`clamp`/`clamp to transparency` for the time
//! address, `receive`/`cast + receive` for the shadow mode) and a tooltip. The strings sit in
//! `.rdata` at `0x00B8E874`–`0x00B8F1A0` in exactly that order, so the order below is the order the
//! loader builds, and the index of each name is its position.
//!
//! Three names the loader registers are *not* in that run — their strings are reused from elsewhere
//! in `.rdata`: `Anim` (3), `Size` (6) and `Time` (7). They are placed by the successor format's
//! `TrackType` `[BF editor]`, and the placement is confirmed by four anchors of the emitter
//! constructor `src: 0x0092CEB0 [decomp]`, which registers the indices it reads: `Start Alpha `
//! (12), `Force` (25), `Rotation Offset` (39) and `Hardness Modifier` (63, the last entry, `0x3f` in
//! the constructor).
//!
//! Two names deserve a note:
//!
//! * `Start Alpha ` and `Start Size ` keep a **trailing space**; `End Alpha` and `End Size` do not.
//!   A reader must store names verbatim — the loader compares them byte for byte.
//! * `AlignY` (43) is Gold's own insert: the successor format's enum numbers `AlphaTest` 43 where
//!   Gold has 44, and every index after it shifts by one.
//!
//! **62 of the 64 names are written by each of the three installs** (`SF2-EFFECTS.md`,
//! SF2-FX-TRACK): `Time` (7) and `Time Address` (61) are registered and appear in no shipped file.
//!
//! One name the shipped files write is **not** in the table: `Texture Division` (2 tracks in each
//! install, 6 in all). It is [`UNREGISTERED_TRACK_NAMES`], i.e. a track the loader has no entry for
//! and therefore ignores. The executable has no bare `Texture Division` string to register: its
//! string index holds only `Particle Texture Division` (`0x00B8EDB8`), `Texture Division U`
//! (`0x00B8EDFC`) and `Texture Division V` (`0x00B8EE34`), all pushed by `src: 0x00930170
//! [decomp]`. The reader keeps the track verbatim and the corpus test counts it, so a typo the
//! loader never learned is visible rather than silently dropped.

/// The track types the loader registers, in index order (`src: 0x00930170 [decomp]`).
pub const TRACK_TYPES: [&str; 64] = [
    "Translate",
    "Rotate",
    "Scale",
    "Anim",
    "Color",
    "Alpha",
    "Size",
    "Time",
    "BlendMode",
    "Light Range",
    "Start Color",
    "End Color",
    "Start Alpha ",
    "End Alpha",
    "Start Radiance",
    "End Radiance",
    "Start Size ",
    "End Size",
    "StartEnd Weight",
    "Random Color",
    "Random Luminance",
    "Random Size",
    "Particle BlendMode",
    "Use Lighting",
    "Shape",
    "Force",
    "Force Direction",
    "Force Variance",
    "Force Gravity",
    "Phase Variance",
    "Phase Start",
    "Rotation Speed",
    "Emitter Geometry",
    "Speed Factor",
    "Playback Mode",
    "Random Force Factor",
    "Particles",
    "Trail Length",
    "Use Radiance",
    "Rotation Offset",
    "Radiance",
    "Shape2",
    "Shape3",
    "AlignY",
    "AlphaTest",
    "Synchrony",
    "Radius",
    "Radius Weight",
    "Phase",
    "Frequency",
    "Height Influence",
    "Sine Size",
    "Particle Texture Division",
    "Texture Division U",
    "Texture Division V",
    "Texture Display",
    "Optical Density",
    "Start Emissive Color",
    "End Emissive Color",
    "HDR Exponent",
    "Glow Alpha",
    "Time Address",
    "Shadow Mode",
    "Hardness Modifier",
];

/// Track type names the shipped files write that the loader has no entry for, and so ignores.
///
/// `Texture Division` is the only one. The image has no bare `Texture Division` string (its string
/// index holds `Particle Texture Division`, `Texture Division U` and `Texture Division V`, all
/// pushed by `src: 0x00930170 [decomp]`), so there is nothing for a loader table to register; the
/// reader keeps the name and keys verbatim and the corpus test counts the tracks (`SF2-FX-TRACK`).
pub const UNREGISTERED_TRACK_NAMES: [&str; 1] = ["Texture Division"];

/// The index of a track type, when the loader knows it.
#[must_use]
pub fn track_index(name: &str) -> Option<usize> {
    TRACK_TYPES.iter().position(|known| *known == name)
}

/// The track types a particle emitter reads: every index `CFxNodeEmitter`'s constructor registers
/// (`src: 0x0092CEB0 [decomp]`, 42 in all, in its order; `SF2-FX-ELEMENT-TRACKS`). This is the
/// measured "what a particle emitter needs" list the mapping in `SF2-EFFECTS.md` works from.
///
/// Note what it does **not** read: `Color` (4) — an emitter's colour comes from `Start Color`/
/// `End Color`; `Light Range` (9); `BlendMode` (8); `Alignment`; and the `Texture Division U`/`V`
/// pair (53, 54), which belongs to the mesh decal side. Those belong to other node classes.
pub const EMITTER_TRACKS: [usize; 42] = [
    0,  // Translate
    1,  // Rotate
    2,  // Scale
    25, // Force
    35, // Random Force Factor
    26, // Force Direction
    27, // Force Variance
    28, // Force Gravity
    29, // Phase Variance
    30, // Phase Start
    31, // Rotation Speed
    39, // Rotation Offset
    33, // Speed Factor
    32, // Emitter Geometry
    12, // Start Alpha
    13, // End Alpha
    56, // Optical Density
    10, // Start Color
    11, // End Color
    57, // Start Emissive Color
    58, // End Emissive Color
    19, // Random Color
    20, // Random Luminance
    38, // Use Radiance
    14, // Start Radiance
    15, // End Radiance
    59, // HDR Exponent
    63, // Hardness Modifier
    16, // Start Size
    17, // End Size
    21, // Random Size
    18, // StartEnd Weight
    22, // Particle BlendMode
    23, // Use Lighting
    52, // Particle Texture Division
    36, // Particles
    34, // Playback Mode
    24, // Shape
    41, // Shape2
    42, // Shape3
    37, // Trail Length
    60, // Glow Alpha
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_indexed_and_holds_the_measured_names() {
        assert_eq!(TRACK_TYPES.len(), 64);
        assert_eq!(track_index("Translate"), Some(0));
        assert_eq!(track_index("Anim"), Some(3));
        assert_eq!(track_index("Start Alpha "), Some(12));
        assert_eq!(track_index("Force"), Some(25));
        assert_eq!(track_index("Rotation Offset"), Some(39));
        assert_eq!(track_index("AlignY"), Some(43));
        assert_eq!(track_index("Hardness Modifier"), Some(63));
        // `Texture Division` is written by four tracks and known to no entry.
        assert_eq!(track_index("Texture Division"), None);
        assert!(UNREGISTERED_TRACK_NAMES.contains(&"Texture Division"));
    }

    #[test]
    fn the_one_unregistered_name_and_the_two_never_written_are_pinned() {
        // Written by the shipped files and known to no loader entry (the exe has no such string).
        assert_eq!(UNREGISTERED_TRACK_NAMES, ["Texture Division"]);
        assert_eq!(track_index("Texture Division"), None);
        // Registered, and written by no effect file of Gold, Faith in Destiny or Demons of the Past.
        assert_eq!(track_index("Time"), Some(7));
        assert_eq!(track_index("Time Address"), Some(61));
        // 62 written + 2 never written = the 64-name table; the unregistered one is not of them.
        assert_eq!(TRACK_TYPES.len(), 64);
        assert!(!TRACK_TYPES
            .iter()
            .any(|name| UNREGISTERED_TRACK_NAMES.contains(name)));
    }

    #[test]
    fn every_emitter_index_names_a_track() {
        // 42 since `Start Color` (10) joined: the constructor registers it (SF2-FX-ELEMENT-TRACKS);
        // the earlier 41-entry list had dropped it.
        assert_eq!(EMITTER_TRACKS.len(), 42);
        for index in EMITTER_TRACKS {
            assert!(TRACK_TYPES.get(index).is_some(), "{index} out of range");
        }
        assert!(EMITTER_TRACKS.contains(&10), "Start Color");
        assert!(EMITTER_TRACKS.contains(&12), "Start Alpha");
        assert!(EMITTER_TRACKS.contains(&63), "Hardness Modifier, 0x3f");
        assert!(
            !EMITTER_TRACKS.contains(&4),
            "the emitter has no Color track"
        );
    }
}

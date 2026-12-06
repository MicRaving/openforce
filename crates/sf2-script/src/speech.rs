// SPDX-License-Identifier: GPL-3.0-or-later
//! How long a speech line holds the script (`SF2-SCRIPT-CMD-CUTSCENESAYTIME`).
//!
//! The engine times a `CutsceneSay` line by its voice file: the stream's bytes over the bit rate
//! of its first MPEG audio frame. A line without a readable clip (or without a speaker the world
//! has) takes a fixed default, and every line gets a short tail.

/// The clip length the engine assumes when it has no readable clip, in seconds
/// (`src: 0x00642E10 [decomp]`).
pub const NO_CLIP_SECONDS: f32 = 5.0;

/// The pause after a line's clip, in seconds (`src: 0x00642E10 [decomp]`).
pub const LINE_TAIL_SECONDS: f32 = 0.5;

/// The speech file's extension (`src: 0x00C9DEFC [data]`).
pub const SPEECH_EXTENSION: &str = ".mp3";

/// How far the engine looks for the first frame (`src: 0x008ED8F0 [decomp]`).
const SCAN_BYTES: usize = 0x32000;

/// Bit rates in kbit/s by the header's index 1..=14: MPEG 1 layers I, II, III, then MPEG 2 and
/// 2.5 layer I and layers II/III (ISO 11172-3 and 13818-3).
const V1_L1: [u16; 14] = [
    32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448,
];
const V1_L2: [u16; 14] = [
    32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384,
];
const V1_L3: [u16; 14] = [
    32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
];
const V2_L1: [u16; 14] = [
    32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256,
];
const V2_L23: [u16; 14] = [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];

/// The bit rate of a frame header, when the four bytes are one: the sync word, a version that is
/// not reserved, a layer, a bit rate index that is neither free nor bad, a defined sample rate and
/// a defined emphasis (`src: 0x008ED8F0 [decomp]`).
fn frame_kbps(header: [u8; 4]) -> Option<u16> {
    let [a, b, c, d] = header;
    let version = (b >> 3) & 3;
    let layer = (b >> 1) & 3;
    let rate = usize::from(c >> 4);
    if a != 0xFF
        || b & 0xE0 != 0xE0
        || version == 1
        || layer == 0
        || rate == 0
        || rate == 15
        || c & 0x0C == 0x0C
        || d & 3 == 2
    {
        return None;
    }
    let table = match (version == 3, layer) {
        (true, 3) => &V1_L1,
        (true, 2) => &V1_L2,
        (true, _) => &V1_L3,
        (false, 3) => &V2_L1,
        (false, _) => &V2_L23,
    };
    table.get(rate - 1).copied()
}

/// The length the engine gives an MP3 clip, in seconds: `(bytes * 8 / 1000) / kbps`, the whole
/// stream counted (tags included) and the bit rate of the first frame
/// (`src: 0x008ED8B0, 0x008ED8F0 [decomp]`). `None` when no frame is found. A variable-rate
/// header (`Xing`) is not read: no shipped speech file has one (**open**).
#[must_use]
pub fn mp3_seconds(bytes: &[u8]) -> Option<f32> {
    let kbps = bytes
        .windows(4)
        .take(SCAN_BYTES)
        .find_map(|w| frame_kbps(w.try_into().ok()?))?;
    let kilobits = (bytes.len() as u64).saturating_mul(8) / 1000;
    Some(kilobits as f32 / f32::from(kbps))
}

/// The files a line's clip is looked for, in the engine's order: under `base` the speaker's
/// gender folder (figures only), then the plain folder; then the same two under `addon1`
/// (`src: 0x00642090 [decomp]`). `gender` is `Some("male")` or `Some("female")` for a figure.
#[must_use]
pub fn speech_paths(text_tag: &str, gender: Option<&str>) -> Vec<String> {
    let mut out = Vec::with_capacity(4);
    for root in ["base", "addon1"] {
        if let Some(g) = gender {
            out.push(format!(
                "{root}\\sound\\speech\\{g}\\{text_tag}{SPEECH_EXTENSION}"
            ));
        }
        out.push(format!(
            "{root}\\sound\\speech\\{text_tag}{SPEECH_EXTENSION}"
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clip_is_its_bytes_over_the_first_frames_bit_rate() {
        // MPEG 1 layer III, 128 kbit/s, 44.1 kHz, behind a tag.
        let mut bytes = vec![0u8; 1024];
        bytes.extend([0xFF, 0xFB, 0x92, 0xC0]);
        bytes.resize(49_635, 0);
        let seconds = mp3_seconds(&bytes).unwrap_or(0.0);
        assert!((seconds - 397.0 / 128.0).abs() < 1e-6, "{seconds}");
    }

    #[test]
    fn bytes_without_a_frame_have_no_length() {
        assert_eq!(mp3_seconds(&[]), None);
        assert_eq!(mp3_seconds(&[0u8; 64]), None);
        // A free-format and a reserved-version header are no frames.
        assert_eq!(mp3_seconds(&[0xFF, 0xFB, 0x02, 0x00]), None);
        assert_eq!(mp3_seconds(&[0xFF, 0xEB, 0x92, 0x00]), None);
    }

    #[test]
    fn a_figures_gender_folder_comes_first() {
        assert_eq!(
            speech_paths("T", Some("male")),
            [
                "base\\sound\\speech\\male\\T.mp3",
                "base\\sound\\speech\\T.mp3",
                "addon1\\sound\\speech\\male\\T.mp3",
                "addon1\\sound\\speech\\T.mp3",
            ]
        );
        assert_eq!(speech_paths("T", None).len(), 2);
    }

    #[test]
    fn a_line_comes_to_its_clip_and_tail_in_steps() {
        // SF2-CUT-SAY: `clip + tail`, rounded to steps, is the line player's whole hold.
        let steps = |seconds: f32| ((seconds + LINE_TAIL_SECONDS) * 10.0).round() as u32;
        assert_eq!(steps(NO_CLIP_SECONDS), 55, "5.0 s and the tail");
        assert_eq!(steps(3.1), 36);
        assert_eq!(steps(0.0), 5, "only the tail");
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! WAV format tags beyond PCM: the formats mods may bring (audio-r59 item 2).
//!
//! Every fixture is generated here from a few bytes, so nothing is read from disk: IMA ADPCM
//! (0x11), Microsoft ADPCM (0x02), IEEE float (3) and MPEG Layer 3 inside a WAV (0x55) each
//! decode to interleaved `i16`; an unknown tag still says "unsupported".

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_audio::{decode, AudioFormat};

/// A RIFF/WAVE with the given `fmt ` payload and `data` payload.
fn wav(fmt: &[u8], data: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(b"WAVE");
    body.extend_from_slice(b"fmt ");
    body.extend_from_slice(&u32::try_from(fmt.len()).unwrap().to_le_bytes());
    body.extend_from_slice(fmt);
    if fmt.len() % 2 == 1 {
        body.push(0);
    }
    body.extend_from_slice(b"data");
    body.extend_from_slice(&u32::try_from(data.len()).unwrap().to_le_bytes());
    body.extend_from_slice(data);
    if data.len() % 2 == 1 {
        body.push(0);
    }
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&u32::try_from(body.len()).unwrap().to_le_bytes());
    out.extend_from_slice(&body);
    out
}

fn fmt_base(tag: u16, channels: u16, rate: u32, align: u16, bits: u16) -> Vec<u8> {
    let mut f = Vec::new();
    f.extend_from_slice(&tag.to_le_bytes());
    f.extend_from_slice(&channels.to_le_bytes());
    f.extend_from_slice(&rate.to_le_bytes());
    // Average bytes per second: exact for the PCM-like tags, a fair figure for the others.
    let byte_rate = rate * u32::from(align) / 64;
    f.extend_from_slice(&byte_rate.to_le_bytes());
    f.extend_from_slice(&align.to_le_bytes());
    f.extend_from_slice(&bits.to_le_bytes());
    f
}

#[test]
fn ieee_float_decodes_to_i16() {
    let mut fmt = fmt_base(3, 1, 22_050, 4, 32);
    fmt.extend_from_slice(&0u16.to_le_bytes());
    let mut data = Vec::new();
    for v in [0.0f32, 0.5, -0.5, 1.0] {
        data.extend_from_slice(&v.to_le_bytes());
    }
    let a = decode(&wav(&fmt, &data)).expect("float wav decodes");
    assert_eq!(a.format, AudioFormat::Wav);
    assert_eq!((a.sample_rate, a.channels, a.frames), (22_050, 1, 4));
    let s: Vec<i16> = a
        .raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| i16::from_le_bytes(*c))
        .collect();
    assert_eq!(s.len(), 4);
    assert_eq!(s[0], 0);
    assert!((i32::from(s[1]) - 16_384).abs() <= 2, "0.5 -> {}", s[1]);
    assert!((i32::from(s[2]) + 16_384).abs() <= 2, "-0.5 -> {}", s[2]);
    assert!(s[3] >= 32_766, "1.0 clips to full scale: {}", s[3]);
}

#[test]
fn ima_adpcm_decodes_a_block() {
    // Mono, 36-byte blocks: a 4-byte header (predictor, step index) and 32 bytes of nibbles =
    // 1 + 64 samples per block.
    let mut fmt = fmt_base(0x11, 1, 8_000, 36, 4);
    fmt.extend_from_slice(&2u16.to_le_bytes());
    fmt.extend_from_slice(&65u16.to_le_bytes());
    let mut block = Vec::new();
    block.extend_from_slice(&1000i16.to_le_bytes());
    block.push(10); // step index
    block.push(0);
    block.extend_from_slice(&[0x77; 32]); // rising nibbles
    let a = decode(&wav(&fmt, &block)).expect("IMA ADPCM decodes");
    assert_eq!((a.sample_rate, a.channels), (8_000, 1));
    assert_eq!(a.frames, 65, "one block = header sample + 64");
    let s0 = i16::from_le_bytes([a.raw[0], a.raw[1]]);
    assert_eq!(s0, 1000, "the first sample is the block predictor");
    let last = i16::from_le_bytes([a.raw[a.raw.len() - 2], a.raw[a.raw.len() - 1]]);
    assert!(last > 1000, "positive nibbles climb: {last}");
}

#[test]
fn ms_adpcm_decodes_a_block() {
    // Mono, 20-byte blocks: 7-byte header + 13 bytes of nibbles = 2 + 26 samples.
    let mut fmt = fmt_base(0x02, 1, 11_025, 20, 4);
    fmt.extend_from_slice(&32u16.to_le_bytes());
    fmt.extend_from_slice(&28u16.to_le_bytes()); // samples per block
    fmt.extend_from_slice(&7u16.to_le_bytes()); // coefficient pairs
    for (a, b) in [
        (256i16, 0i16),
        (512, -256),
        (0, 0),
        (192, 64),
        (240, 0),
        (460, -208),
        (392, -232),
    ] {
        fmt.extend_from_slice(&a.to_le_bytes());
        fmt.extend_from_slice(&b.to_le_bytes());
    }
    let mut block = vec![0u8]; // predictor 0
    block.extend_from_slice(&16i16.to_le_bytes()); // delta
    block.extend_from_slice(&500i16.to_le_bytes()); // sample 1
    block.extend_from_slice(&400i16.to_le_bytes()); // sample 2
    block.extend_from_slice(&[0x11; 13]);
    let a = decode(&wav(&fmt, &block)).expect("MS ADPCM decodes");
    assert_eq!((a.sample_rate, a.channels), (11_025, 1));
    assert_eq!(a.frames, 28);
    // The header carries the two seed samples, oldest first.
    let s: Vec<i16> = a
        .raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| i16::from_le_bytes(*c))
        .collect();
    assert_eq!((s[0], s[1]), (400, 500));
}

#[test]
fn mp3_inside_a_wav_decodes_through_the_mpeg_path() {
    // Two silent MPEG1 Layer III 128 kbps / 44.1 kHz stereo frames (417 bytes each).
    let mut frames = Vec::new();
    for _ in 0..4 {
        let start = frames.len();
        frames.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        frames.resize(start + 417, 0);
    }
    // WAVEFORMATEX + MPEGLAYER3WAVEFORMAT extra (12 bytes).
    let mut fmt = fmt_base(0x55, 2, 44_100, 1, 0);
    fmt.extend_from_slice(&12u16.to_le_bytes());
    fmt.extend_from_slice(&1u16.to_le_bytes()); // wID
    fmt.extend_from_slice(&2u32.to_le_bytes()); // fdwFlags
    fmt.extend_from_slice(&417u16.to_le_bytes()); // block size
    fmt.extend_from_slice(&1u16.to_le_bytes()); // frames per block
    fmt.extend_from_slice(&0u16.to_le_bytes()); // codec delay
    let a = decode(&wav(&fmt, &frames)).expect("MP3-in-WAV decodes");
    assert_eq!(a.format, AudioFormat::Wav);
    assert_eq!((a.sample_rate, a.channels), (44_100, 2));
    assert!(a.frames > 0);
}

#[test]
fn an_unknown_tag_is_reported_as_unsupported() {
    let fmt = fmt_base(0x1234, 1, 8_000, 2, 16);
    let err = decode(&wav(&fmt, &[0; 8])).expect_err("tag 0x1234 is not decodable");
    assert!(format!("{err:?}").to_lowercase().contains("unsupported"));
}

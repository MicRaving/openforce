// SPDX-License-Identifier: GPL-3.0-or-later
//! Audio import: a sound is checked by `sf-audio`'s decoders and copied unchanged.
//!
//! The decoders read RIFF/WAVE, MPEG audio (MP3), ADTS AAC, Ogg Vorbis, Ogg Opus and FLAC
//! (`sf_audio::decode`). The file is decoded in full to prove it plays, and the target keeps the
//! source's bytes and its container: `sound/<name>.wav`, `.mp3`, `.aac`, `.ogg` (Vorbis), `.opus`
//! or `.flac`. The report carries the format, the channel count, the sample rate and the
//! duration. An Ogg file that is not Vorbis or Opus is refused by the same decode.

use sf_audio::decode::{AudioFormat, DecodedAudio};

use super::{target_stem, Error, Kind, Prepared, SOUND_DIR};

/// The most channels a sound may have.
pub const MAX_CHANNELS: u16 = 2;

/// What a sound file holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioInfo {
    pub format: AudioFormat,
    pub channels: u16,
    pub sample_rate: u32,
    pub frames: u64,
    /// Length in microseconds.
    pub duration_us: u64,
    /// Bytes at the end (or start) of the file the decoder could not read as audio.
    pub skipped_bytes: u64,
}

impl AudioInfo {
    /// `12.345 s`
    pub fn duration_text(&self) -> String {
        format!("{:.3} s", self.duration_us as f64 / 1_000_000.0)
    }

    /// `wav, 2 ch, 44100 Hz, 3.250 s`
    pub fn line(&self) -> String {
        format!(
            "{}, {} ch, {} Hz, {}",
            self.format.label(),
            self.channels,
            self.sample_rate,
            self.duration_text()
        )
    }
}

fn info_of(decoded: &DecodedAudio) -> AudioInfo {
    AudioInfo {
        format: decoded.format,
        channels: decoded.channels,
        sample_rate: decoded.sample_rate,
        frames: decoded.frames,
        duration_us: decoded.duration_us().unwrap_or(0),
        skipped_bytes: decoded.skipped_bytes,
    }
}

/// Decode a sound fully and describe it. Errors: an unknown container, a decode failure, no
/// samples, or more than [`MAX_CHANNELS`] channels.
pub fn probe(name: &str, bytes: &[u8]) -> Result<AudioInfo, Error> {
    let decoded =
        sf_audio::decode::decode(bytes).map_err(|e| Error::Invalid(format!("{name}: {e}")))?;
    let info = info_of(&decoded);
    if info.frames == 0 || info.sample_rate == 0 {
        return Err(Error::Invalid(format!("{name}: the sound has no samples")));
    }
    if info.channels == 0 || info.channels > MAX_CHANNELS {
        return Err(Error::Invalid(format!(
            "{name}: {} channels (mono or stereo only)",
            info.channels
        )));
    }
    Ok(info)
}

/// The extension a container is written with.
fn extension(format: AudioFormat) -> Option<&'static str> {
    match format {
        AudioFormat::Wav => Some("wav"),
        AudioFormat::Mp3 => Some("mp3"),
        AudioFormat::Aac => Some("aac"),
        // The converted audio the game prefers (audio-r48) and the lossless source a player may
        // drop in; the import manager copies either unchanged, as it does the rest.
        AudioFormat::Opus => Some("opus"),
        AudioFormat::Flac => Some("flac"),
        // Ogg Vorbis keeps its `.ogg` name; the playback front decodes it like the other containers.
        AudioFormat::Vorbis => Some("ogg"),
        AudioFormat::Unknown => None,
    }
}

/// Check one sound and keep its bytes: the target is `sound/<stem>.<ext>`.
pub fn prepare(name: &str, bytes: &[u8]) -> Result<Prepared, Error> {
    let info = probe(name, bytes)?;
    let ext = extension(info.format).ok_or_else(|| {
        Error::Unsupported(format!(
            "{name}: not a sound the importer reads (WAV, MP3, AAC, Ogg Vorbis, Opus, FLAC)"
        ))
    })?;
    let stem = target_stem(name)?;
    let mut warnings = Vec::new();
    if info.skipped_bytes > 0 {
        warnings.push(format!(
            "{} bytes of the file are not audio (a tag, a prefix or a damaged tail); they are kept",
            info.skipped_bytes
        ));
    }
    Ok(Prepared {
        kind: Kind::Audio,
        target: format!("{SOUND_DIR}/{stem}.{ext}"),
        bytes: bytes.to_vec(),
        sidecar: None,
        textures: Vec::new(),
        summary: info.line(),
        warnings,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A mono 16-bit 22050 Hz WAV of `frames` samples.
    pub(crate) fn synthetic_wav(frames: u32) -> Vec<u8> {
        let data_len = frames * 2;
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&(36 + data_len).to_le_bytes());
        v.extend_from_slice(b"WAVE");
        v.extend_from_slice(b"fmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes()); // PCM
        v.extend_from_slice(&1u16.to_le_bytes()); // mono
        v.extend_from_slice(&22_050u32.to_le_bytes());
        v.extend_from_slice(&44_100u32.to_le_bytes()); // bytes per second
        v.extend_from_slice(&2u16.to_le_bytes()); // block align
        v.extend_from_slice(&16u16.to_le_bytes()); // bits
        v.extend_from_slice(b"data");
        v.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..frames {
            let s = (i % 100) as i16 * 100;
            v.extend_from_slice(&s.to_le_bytes());
        }
        v
    }

    #[test]
    fn a_wav_is_checked_and_kept() {
        let wav = synthetic_wav(2205);
        let info = probe("bell.wav", &wav).unwrap();
        assert_eq!(info.format, AudioFormat::Wav);
        assert_eq!(
            (info.channels, info.sample_rate, info.frames),
            (1, 22_050, 2205)
        );
        assert_eq!(info.duration_us, 100_000);
        assert_eq!(info.duration_text(), "0.100 s");
        let prepared = prepare("Big Bell.WAV", &wav).unwrap();
        assert_eq!(prepared.target, "sound/big_bell.wav");
        assert_eq!(prepared.bytes, wav);
        assert!(prepared.warnings.is_empty());
    }

    /// A 0.25 s mono tone at 22050 Hz in Ogg Vorbis (`crates/sf-audio/tests/fixtures`, made by
    /// ffmpeg; synthetic, not game data).
    const VORBIS: &[u8] =
        include_bytes!("../../../../crates/sf-audio/tests/fixtures/tone_mono_22k_ogg.sample");

    #[test]
    fn an_ogg_vorbis_is_checked_by_decoding_and_kept_as_ogg() {
        let info = probe("tone.ogg", VORBIS).unwrap();
        assert_eq!(info.format, AudioFormat::Vorbis);
        assert_eq!((info.channels, info.sample_rate), (1, 22_050));
        assert!(info.line().starts_with("vorbis, 1 ch, 22050 Hz, "));
        let prepared = prepare("Tone.OGG", VORBIS).unwrap();
        assert_eq!(prepared.target, "sound/tone.ogg");
        assert_eq!(prepared.bytes, VORBIS);
    }

    #[test]
    fn refusals() {
        assert!(prepare("junk.wav", b"definitely not audio").is_err());
        assert!(prepare("empty.wav", &[]).is_err());
        // An Ogg page with no Vorbis or Opus header is not a sound the importer reads.
        let ogg = b"OggS\0\x02\0\0\0\0\0\0\0\0".to_vec();
        assert!(prepare("song.ogg", &ogg).is_err());
        let wav = synthetic_wav(2205);
        assert!(prepare("cut.wav", &wav[..20]).is_err());
    }
}

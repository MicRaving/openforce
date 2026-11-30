// SPDX-License-Identifier: GPL-3.0-or-later
//! ADTS AAC: the cutscene audio's engine-side stream form, and the exact sample window.
//!
//! `docs/DECISIONS.md` **D22** fixes the playback dependency budget at `openh264` + the existing
//! `symphonia`. The video half is Annex-B H.264 ([`sf_io::h264`]); the audio half is **ADTS
//! AAC**, chosen for the same reason: an ADTS frame is self-delimiting (a 7- or 9-byte header
//! states its own length), so `symphonia`'s ADTS reader consumes the stream with **no demuxer**
//! and no container parsing.
//!
//! # The sample window, and why the decoded length is not the delivered length
//!
//! ADTS has **no gapless metadata**. ffmpeg's native AAC encoder prepends 1,024 samples of
//! encoder delay and pads the tail to a whole 1,024-sample frame; the MP4 artefact signals both
//! through its edit list (`ffprobe` reports `initial_padding = 1024` on the produced files), but
//! a bare ADTS stream cannot. The container, meanwhile, states the clip's duration exactly.
//!
//! So the delivered PCM is **defined**, not trimmed by feel:
//!
//! `delivered = decoded[`AAC_ENCODER_DELAY_FRAMES` .. AAC_ENCODER_DELAY_FRAMES + round(duration
//! x rate))`
//!
//! and the window must fit inside what the decoder produced. The result is exactly
//! `duration x rate` sample frames - the number the container's duration implies - and
//! [`FittedAudio`] records the front and back counts that were removed, so the trim is visible
//! in every report. A stream too short to cover the window is a **named refusal**, never a
//! shortened cue: the audio would otherwise drift away from the pictures.
//!
//! The 1,024 is a property of the encoder the transcode pins (`libx264`'s AAC sibling in the
//! same ffmpeg invocation), measured on the produced MP4s - not a guess about AAC in general.

use sf_core::error::{Error, ErrorKind, R};

use crate::decode::{AudioFormat, DecodedAudio};

/// The samples of encoder delay ffmpeg's native AAC encoder prepends. Measured on the produced
/// MP4s as the audio track's `initial_padding` (1,024 on all six with audio).
pub const AAC_ENCODER_DELAY_FRAMES: u64 = 1024;

/// True when `bytes` begins with an ADTS sync word: 12 sync bits set and a layer field of `00`.
///
/// This is deliberately stricter than the MPEG frame test (11 sync bits), so an ADTS frame is
/// never classified as MPEG audio.
pub fn is_adts(bytes: &[u8]) -> bool {
    match (bytes.first().copied(), bytes.get(1).copied()) {
        (Some(0xFF), Some(second)) => second & 0xF6 == 0xF0,
        _ => false,
    }
}

/// The decoded cue and the exact window taken from it.
#[derive(Clone, Debug)]
pub struct FittedAudio {
    /// The PCM window: exactly `target_frames` sample frames at the decoder's shape.
    pub audio: DecodedAudio,
    /// Sample frames the ADTS decoder produced, padding included.
    pub decoded_frames: u64,
    /// Encoder-delay frames removed from the front.
    pub trim_front: u64,
    /// Tail padding removed.
    pub trim_back: u64,
    /// The window's length: `round(duration x sample_rate)`.
    pub target_frames: u64,
}

/// Cut the encoder delay and the padding off `decoded` so exactly `duration x rate` sample
/// frames remain.
///
/// Errors: a zero rate or channel count, a duration that is not finite and positive, a decoder
/// whose PCM length disagrees with its reported frame count, or a stream that does not cover
/// the window (the refusal names all three counts).
pub fn fit_to_duration(decoded: &DecodedAudio, duration_seconds: f64) -> R<FittedAudio> {
    fit_window(
        decoded,
        duration_seconds,
        AAC_ENCODER_DELAY_FRAMES,
        AudioFormat::Aac,
        "aac",
    )
}

/// Cut an **Opus** cue to exactly `duration x rate` sample frames.
///
/// Opus has no decoder delay of its own to remove: the Ogg `OpusHead` states a pre-skip, and
/// [`crate::opus::decode_opus`] already drops it (RFC 7845), so the decoded PCM starts on the
/// first sample the container's duration counts. The window therefore starts at zero and only
/// the tail padding is trimmed.
pub fn fit_opus_window(decoded: &DecodedAudio, duration_seconds: f64) -> R<FittedAudio> {
    fit_window(decoded, duration_seconds, 0, AudioFormat::Opus, "opus")
}

fn fit_window(
    decoded: &DecodedAudio,
    duration_seconds: f64,
    front_frames: u64,
    format: AudioFormat,
    label: &str,
) -> R<FittedAudio> {
    if decoded.sample_rate == 0 || decoded.channels == 0 {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "{label}: the decoded cue has no sample rate or no channels"
        )));
    }
    if !duration_seconds.is_finite() || duration_seconds <= 0.0 {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "{label}: the container duration {duration_seconds} s is not a positive finite number"
        )));
    }
    let rate = f64::from(decoded.sample_rate);
    let wanted = (duration_seconds * rate).round();
    if !wanted.is_finite() || wanted < 1.0 || wanted > u64::MAX as f64 {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "{label}: {duration_seconds} s at {} Hz is not a usable sample count",
            decoded.sample_rate
        )));
    }
    let target = wanted as u64;

    let channels = usize::from(decoded.channels);
    let bytes_per_frame = channels.checked_mul(2).ok_or_else(|| {
        Error::new(ErrorKind::Limit)
            .context(format!("{label}: a channel count overflows the frame size"))
    })?;
    let expected_bytes = u64::try_from(bytes_per_frame)
        .ok()
        .and_then(|n| n.checked_mul(decoded.frames))
        .and_then(|n| usize::try_from(n).ok());
    if expected_bytes != Some(decoded.raw.len()) {
        return Err(Error::new(ErrorKind::Schema)
            .context(format!(
                "{label}: the decoder's frame count and its PCM length disagree"
            ))
            .context(format!(
                "{} frames x {} channel(s) x 2 bytes is not {} bytes",
                decoded.frames,
                channels,
                decoded.raw.len()
            )));
    }

    let front = front_frames.min(decoded.frames);
    let needed = front.checked_add(target).ok_or_else(|| {
        Error::new(ErrorKind::Limit).context(format!("{label}: the sample window overflows"))
    })?;
    if decoded.frames < needed {
        return Err(Error::new(ErrorKind::Schema)
            .context(format!(
                "{label}: the stream is shorter than the container's duration"
            ))
            .context(format!(
                "container wants {} frames at {} Hz; the stream decoded {} ({} front delay + {} wanted)",
                target, decoded.sample_rate, decoded.frames, front, target
            )));
    }
    let start = usize::try_from(front)
        .ok()
        .and_then(|n| n.checked_mul(bytes_per_frame))
        .ok_or_else(|| {
            Error::new(ErrorKind::Limit).context(format!("{label}: the window start overflows"))
        })?;
    let end = usize::try_from(needed)
        .ok()
        .and_then(|n| n.checked_mul(bytes_per_frame))
        .ok_or_else(|| {
            Error::new(ErrorKind::Limit).context(format!("{label}: the window end overflows"))
        })?;
    let raw = decoded.raw.get(start..end).ok_or_else(|| {
        Error::new(ErrorKind::Schema).context(format!(
            "{label}: the sample window lies outside the decoded PCM"
        ))
    })?;

    Ok(FittedAudio {
        audio: DecodedAudio {
            format,
            sample_rate: decoded.sample_rate,
            channels: decoded.channels,
            frames: target,
            skipped_bytes: 0,
            raw: raw.to_vec(),
        },
        decoded_frames: decoded.frames,
        trim_front: front,
        trim_back: decoded.frames.saturating_sub(needed),
        target_frames: target,
    })
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn pcm(frames: u64, rate: u32, channels: u16) -> DecodedAudio {
        let mut raw = Vec::new();
        for frame in 0..frames {
            for channel in 0..u64::from(channels) {
                let value = i16::try_from((frame + channel) % 1000).unwrap_or(0);
                raw.extend_from_slice(&value.to_le_bytes());
            }
        }
        DecodedAudio {
            format: AudioFormat::Aac,
            sample_rate: rate,
            channels,
            frames,
            skipped_bytes: 0,
            raw,
        }
    }

    #[test]
    fn an_adts_sync_word_is_recognised_and_an_mpeg_frame_is_not_mistaken_for_one() {
        assert!(is_adts(&[0xFF, 0xF1, 0x50, 0x80, 0x00, 0x1F, 0xFC]));
        assert!(is_adts(&[0xFF, 0xF9]));
        assert!(!is_adts(&[0xFF, 0xFB, 0x90, 0x00])); // MPEG-1 Layer III
        assert!(!is_adts(&[0x49, 0x44, 0x33])); // "ID3"
        assert!(!is_adts(&[]));
    }

    #[test]
    fn the_window_is_exactly_duration_times_rate_and_the_trim_is_reported() {
        // 10,000 decoded frames at 44.1 kHz, a 0.1 s window: 4,410 frames delivered.
        let decoded = pcm(10_000, 44_100, 2);
        let fitted = fit_to_duration(&decoded, 0.1).unwrap();
        assert_eq!(fitted.target_frames, 4_410);
        assert_eq!(fitted.audio.frames, 4_410);
        assert_eq!(fitted.trim_front, AAC_ENCODER_DELAY_FRAMES);
        assert_eq!(fitted.trim_back, 10_000 - 1_024 - 4_410);
        assert_eq!(fitted.audio.raw.len(), 4_410 * 2 * 2);
        assert_eq!(fitted.audio.format, AudioFormat::Aac);

        // The first delivered sample is the first sample after the encoder delay.
        let decoded_first = decoded.raw[1_024 * 4..1_024 * 4 + 4].to_vec();
        assert_eq!(&fitted.audio.raw[..4], &decoded_first[..]);
    }

    #[test]
    fn a_stream_shorter_than_the_duration_is_refused_by_name() {
        let decoded = pcm(2_000, 44_100, 2);
        let err = fit_to_duration(&decoded, 1.0).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Schema);
        let text = err.to_string();
        assert!(
            text.contains("shorter than the container's duration"),
            "{text}"
        );
        assert!(text.contains("44100"), "{text}");
    }

    #[test]
    fn a_duration_that_is_not_positive_and_finite_is_refused() {
        let decoded = pcm(2_000, 44_100, 2);
        for duration in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(fit_to_duration(&decoded, duration).is_err(), "{duration}");
        }
    }

    #[test]
    fn a_frame_count_that_disagrees_with_the_pcm_is_refused() {
        let mut decoded = pcm(1_000, 44_100, 2);
        decoded.frames = 999;
        let err = fit_to_duration(&decoded, 0.001).unwrap_err();
        assert!(err.to_string().contains("disagree"), "{err}");
    }

    #[test]
    fn an_opus_cue_is_cut_without_a_front_delay() {
        // One second at 48 kHz plus 100 sample frames of tail padding.
        let mut decoded = pcm(48_100, 48_000, 2);
        decoded.format = AudioFormat::Opus;
        let fitted = fit_opus_window(&decoded, 1.0).expect("the window fits");
        assert_eq!(fitted.target_frames, 48_000);
        assert_eq!(fitted.audio.frames, 48_000);
        assert_eq!(fitted.trim_front, 0, "Opus decodes from its first sample");
        assert_eq!(fitted.trim_back, 100);
        assert_eq!(fitted.audio.format, AudioFormat::Opus);
        // The delivered window starts at the first decoded sample.
        assert_eq!(&fitted.audio.raw[..4], &decoded.raw[..4]);
    }

    #[test]
    fn an_opus_cue_shorter_than_the_duration_is_refused_by_name() {
        let decoded = pcm(47_000, 48_000, 2);
        let err = fit_opus_window(&decoded, 1.0).unwrap_err();
        let text = err.to_string();
        assert_eq!(err.kind(), ErrorKind::Schema);
        assert!(text.contains("opus"), "{text}");
        assert!(
            text.contains("shorter than the container's duration"),
            "{text}"
        );
    }
}

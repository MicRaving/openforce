// SPDX-License-Identifier: GPL-3.0-or-later
//! The Opus half of the engine pair on the real corpus: decode `video.extract`'s audio and check
//! that the delivered window is exactly the container's duration at the Opus rate.
//!
//! Skips when the installation or ffmpeg is absent; the unit tests in `src/adts.rs` cover the
//! window arithmetic (and the ADTS form an older install still has) without either.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_audio::adts::fit_opus_window;
use sf_audio::opus::{decode_opus, is_ogg_opus, OPUS_RATE};
use sf_io::bik::Bik;
use sf_io::bik_transcode::Transcoder;
use std::path::PathBuf;

fn install() -> Option<PathBuf> {
    let root = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL")?);
    [root.join("videos"), root.join("shard0").join("videos")]
        .into_iter()
        .find(|dir| dir.join("intro3.bik").is_file())
}

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sf-opus-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("scratch");
    root
}

#[test]
#[ignore = "heavy: decodes the cutscene audio, about 3.5 min"]
fn the_cutscene_audio_window_equals_the_containers_duration() {
    let Some(dir) = install() else {
        eprintln!("SKIP the_cutscene_audio_window: SPELLFORCE_INSTALL/videos absent");
        return;
    };
    let Ok(driver) = Transcoder::locate() else {
        eprintln!("SKIP the_cutscene_audio_window: ffmpeg is absent");
        return;
    };
    let input = dir.join("intro3.bik");
    let bytes = std::fs::read(&input).expect("read the .bik");
    let container = Bik::parse(&bytes).expect("parse the container").summary();

    let root = scratch("window");
    let streams = driver
        .transcode_streams(&input, &root)
        .expect("the stream pair is produced and its frame count checked");
    let audio_path = streams.audio.as_ref().expect("intro3 has audio");
    let audio_bytes = std::fs::read(audio_path).expect("read the audio stream");
    assert!(
        is_ogg_opus(&audio_bytes),
        "the stage writes an Ogg Opus stream"
    );

    let decoded = decode_opus(&audio_bytes).expect("the Opus stream decodes");
    assert_eq!(decoded.format, sf_audio::AudioFormat::Opus);
    assert_eq!(
        decoded.sample_rate, OPUS_RATE,
        "Opus always decodes at its native 48 kHz"
    );
    let fitted = fit_opus_window(&decoded, container.duration_seconds).expect("the window fits");
    let wanted = (container.duration_seconds * f64::from(decoded.sample_rate)).round() as u64;
    assert_eq!(fitted.target_frames, wanted);
    assert_eq!(fitted.audio.frames, fitted.target_frames);
    assert_eq!(
        fitted.trim_front, 0,
        "the decoder already dropped the pre-skip"
    );
    assert_eq!(
        fitted.trim_back,
        decoded.frames - fitted.target_frames,
        "only the tail padding is trimmed"
    );
    eprintln!(
        "intro3 audio: {} decoded frames at {} Hz, delivered {} (front {}, back {})",
        decoded.frames,
        decoded.sample_rate,
        fitted.target_frames,
        fitted.trim_front,
        fitted.trim_back
    );

    // Determinism: the same bytes decode to the same PCM twice.
    let again = decode_opus(&audio_bytes).expect("decode again");
    assert_eq!(decoded.frames, again.frames);
    assert_eq!(decoded.raw, again.raw);

    let _ = std::fs::remove_dir_all(root);
}

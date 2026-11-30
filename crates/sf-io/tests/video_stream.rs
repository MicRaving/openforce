// SPDX-License-Identifier: GPL-3.0-or-later
//! The H.264 half of the engine pair on the real corpus: `video.extract`'s Annex-B stream,
//! decoded by `openh264`, checked against the Bink container's own numbers.
//!
//! The synthetic bitstreams in `src/h264.rs` and `src/av1.rs` cover the readers, the frame counts
//! and the malformed-stream refusals without either a corpus or ffmpeg. These tests add the real
//! pictures: the frame count, the (cropped) picture size, the distinct-picture check and the
//! two-decode determinism of an actual cutscene.
//!
//! AV1 is no longer encoded (owner ruling 2026-11-24) but is still decoded by the player; its
//! decode path is covered by the synthetic streams in `src/av1.rs` and the installs that hold
//! round-50 pairs.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_io::av1::{verify, ExpectedVideo};
use sf_io::bik::Bik;
use sf_io::bik_transcode::Transcoder;
use sf_io::h264::{count_access_units, decode_stream, split_access_units};
use std::path::PathBuf;

fn install() -> Option<PathBuf> {
    let root = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL")?);
    [root.join("videos"), root.join("shard0").join("videos")]
        .into_iter()
        .find(|dir| dir.join("intro3.bik").is_file())
}

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sf-vstream-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("scratch");
    root
}

/// The byte offset of the stream's last access unit: cutting there removes exactly the last
/// frame, the positive control for the frame-count check.
fn last_access_unit_start(bytes: &[u8]) -> usize {
    split_access_units(bytes)
        .expect("the stream splits")
        .last()
        .expect("an access unit")
        .start
}

#[test]
#[ignore = "heavy: decodes a real cutscene twice, about 3.5 min"]
fn the_real_stream_decodes_to_the_containers_frame_count_and_is_deterministic() {
    let Some(dir) = install() else {
        eprintln!("SKIP the_real_stream_decodes: SPELLFORCE_INSTALL/videos absent");
        return;
    };
    let Ok(driver) = Transcoder::locate() else {
        eprintln!("SKIP the_real_stream_decodes: ffmpeg is absent");
        return;
    };
    let input = dir.join("intro3.bik");
    let container_bytes = std::fs::read(&input).expect("read the .bik");
    let container = Bik::parse(&container_bytes)
        .expect("parse the container")
        .summary();

    let root = scratch("decode");
    let started = std::time::Instant::now();
    let streams = driver
        .transcode_streams(&input, &root)
        .expect("the stream pair is produced and its frame count checked");
    let extract_seconds = started.elapsed().as_secs_f64();
    assert_eq!(streams.access_units, container.frames);

    let video = std::fs::read(&streams.video).expect("read the H.264 stream");
    assert!(
        sf_io::av1::is_h264(&video),
        "the stage writes an Annex-B H.264 stream"
    );
    assert_eq!(count_access_units(&video).expect("walk"), container.frames);

    // The picture the stream must show is the container's frame with the baked bars removed.
    let crop = streams.crop.expect("intro3 is letterboxed");
    let picture = (crop.width, crop.height);
    assert_eq!((crop.x, crop.y), (0, 94));
    assert_eq!(picture, (720, 388));

    let started = std::time::Instant::now();
    let mut hashes: Vec<u64> = Vec::new();
    let first = decode_stream(&video, |frame| {
        hashes.push(frame.hash);
        Ok(())
    })
    .expect("the real stream decodes");
    let decode_seconds = started.elapsed().as_secs_f64();
    assert_eq!(first.frames, container.frames as u64);
    assert_eq!((first.width, first.height), picture);
    eprintln!(
        "first three hashes: {:?}, last three: {:?}",
        hashes.get(..3),
        hashes.get(hashes.len().saturating_sub(3)..)
    );
    let mut distinct = hashes.clone();
    distinct.sort_unstable();
    distinct.dedup();
    assert!(distinct.len() > 1, "the stream is not a still");
    verify(
        &first,
        &ExpectedVideo {
            frames: container.frames as u64,
            width: picture.0,
            height: picture.1,
        },
    )
    .expect("the stream agrees with the container, cropped");

    let second = decode_stream(&video, |_| Ok(())).expect("decode again");
    assert_eq!(
        first.hash_chain, second.hash_chain,
        "the same bytes hash the same"
    );
    assert_eq!(first.first_hash, second.first_hash);
    assert_eq!(first.last_hash, second.last_hash);
    eprintln!(
        "intro3 video: {} frames {}x{}, extract {extract_seconds:.2} s, decode {decode_seconds:.2} s, \
         first {:016x}, last {:016x}",
        first.frames,
        first.width,
        first.height,
        first.first_hash.unwrap_or(0),
        first.last_hash.unwrap_or(0)
    );

    // The positive control for the frame-count check: cut the stream before the last access unit,
    // so exactly the last frame is missing, and the same verification must refuse, naming the
    // count.
    let keep = last_access_unit_start(&video);
    let truncated = video.get(..keep).expect("a prefix of the stream");
    assert_eq!(
        count_access_units(truncated).expect("walk"),
        container.frames - 1
    );
    let short = decode_stream(truncated, |_| Ok(())).expect("a truncated stream still decodes");
    assert_eq!(short.frames, first.frames - 1);
    let err = verify(
        &short,
        &ExpectedVideo {
            frames: container.frames as u64,
            width: picture.0,
            height: picture.1,
        },
    )
    .expect_err("one missing frame is a refusal");
    assert!(
        err.to_string().contains("frames: container states"),
        "{err}"
    );

    let _ = std::fs::remove_dir_all(root);
}

/// The coverage run: every shipped cutscene through extract + decode, with the per-file numbers
/// printed. Opt-in because it re-encodes all seven (`SPELLFORCE_PLAY_ALL=1`).
#[test]
#[ignore = "heavy: decodes all seven cutscenes, many minutes"]
fn all_seven_decode_to_their_containers_numbers() {
    if std::env::var_os("SPELLFORCE_PLAY_ALL").is_none() {
        eprintln!("SKIP all_seven_decode: set SPELLFORCE_PLAY_ALL=1 to run the full decode");
        return;
    }
    let Some(dir) = install() else {
        eprintln!("SKIP all_seven_decode: SPELLFORCE_INSTALL/videos absent");
        return;
    };
    let Ok(driver) = Transcoder::locate() else {
        eprintln!("SKIP all_seven_decode: ffmpeg is absent");
        return;
    };
    let root = scratch("all-seven");
    let mut total_frames = 0u64;
    let mut total_seconds = 0.0f64;
    let mut total_decode = 0.0f64;
    let started = std::time::Instant::now();
    for name in [
        "credits", "extro", "extro2", "extro3", "intro", "intro2", "intro3",
    ] {
        let input = dir.join(format!("{name}.bik"));
        let bytes = std::fs::read(&input).expect("read the .bik");
        let container = Bik::parse(&bytes).expect("parse").summary();
        let streams = driver
            .transcode_streams(&input, &root)
            .unwrap_or_else(|e| panic!("{name} was refused: {e}"));
        let video = std::fs::read(&streams.video).expect("read video");
        let picture = streams
            .crop
            .map(|c| (c.width, c.height))
            .unwrap_or((container.width, container.height));
        let decode_started = std::time::Instant::now();
        let mut distinct = std::collections::BTreeSet::new();
        let report = decode_stream(&video, |frame| {
            distinct.insert(frame.hash);
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        total_decode += decode_started.elapsed().as_secs_f64();
        verify(
            &report,
            &ExpectedVideo {
                frames: container.frames as u64,
                width: picture.0,
                height: picture.1,
            },
        )
        .unwrap_or_else(|e| panic!("{name} disagrees with its container: {e}"));
        assert!(distinct.len() > 1, "{name} is a still");
        total_frames += report.frames;
        total_seconds += container.duration_seconds;
        eprintln!(
            "{name}: {}/{} frames, {}x{}, {:.2} s, audio {}, first {:016x}, last {:016x}",
            report.frames,
            container.frames,
            report.width,
            report.height,
            container.duration_seconds,
            if container.audio { "yes" } else { "no" },
            report.first_hash.unwrap_or(0),
            report.last_hash.unwrap_or(0)
        );
    }
    eprintln!(
        "total: {total_frames} frames / {total_seconds:.2} s, decode {total_decode:.2} s, \
         wall {:.2} s",
        started.elapsed().as_secs_f64()
    );
    let _ = std::fs::remove_dir_all(root);
}

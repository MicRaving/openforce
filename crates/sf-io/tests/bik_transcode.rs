// SPDX-License-Identifier: GPL-3.0-or-later
//! The transcode acceptance on the real corpus (`docs/DECISIONS.md` D7/D21a).
//!
//! Three properties, in the order they can fail:
//!
//! 1. **the container states what the documentation records** - every shipped `.bik` parses,
//!    and its frame count, picture size, audio presence and `frames / fps` length are the ones
//!    `docs/FORMATS.md` §11 pins (the totals and the per-file shape are asserted here);
//! 2. **the produced file agrees with the container** - one cutscene is actually transcoded
//!    when `ffmpeg` is present, and the driver's own checks are the acceptance: duration within
//!    [`DURATION_TOLERANCE_SECONDS`], the container's picture size, audio exactly where the
//!    container declares it;
//! 3. **the crop pass measures the documented crops** - all seven movies, and the one whose
//!    `cropdetect` log (854 KiB) stalled a setup converts end to end with its progress moving
//!    (`docs/spec/VIDEO-01.md`, VIDEO-01-03 and VIDEO-01-08).
//!
//! All skip when the corpus (env `SPELLFORCE_INSTALL`) or ffmpeg is absent, and the transcode
//! writes only into a per-process directory under the system temporary directory, deleted at
//! the end of the test.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_io::bik::Bik;
use sf_io::bik_transcode::{Transcoder, DURATION_TOLERANCE_SECONDS};
use std::path::{Path, PathBuf};

/// The seven stems, in the documented order.
const STEMS: [&str; 7] = [
    "credits", "extro", "extro2", "extro3", "intro", "intro2", "intro3",
];

/// The `videos` directory of the installation (`videos` or `shard0/videos`), when present.
fn videos_dir() -> Option<PathBuf> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")?;
    let install = PathBuf::from(install);
    let candidates = [
        install.join("videos"),
        install.join("shard0").join("videos"),
    ];
    let found: Vec<PathBuf> = candidates.into_iter().filter(|p| p.is_dir()).collect();
    if found.is_empty() {
        return None;
    }
    // All seven must be readable from wherever the first directory is; otherwise skip rather
    // than report a partial population as the population.
    let dir = found.first()?.clone();
    let complete = STEMS.iter().all(|s| dir.join(format!("{s}.bik")).is_file());
    complete.then_some(dir)
}

fn read_bik(path: &Path) -> Bik<'static> {
    // The test owns the bytes for the whole body; a leak keeps the borrow simple and the
    // process is short-lived.
    let bytes: &'static [u8] = Box::leak(std::fs::read(path).unwrap().into_boxed_slice());
    Bik::parse(bytes).unwrap()
}

#[test]
#[ignore = "heavy: opens every cutscene container, about 1 min"]
fn corpus_every_cutscene_matches_the_documented_container_numbers() {
    let Some(dir) = videos_dir() else {
        eprintln!("SKIP corpus_every_cutscene: SPELLFORCE_INSTALL/videos absent");
        return;
    };
    let mut frames = 0usize;
    let mut seconds = 0.0f64;
    let mut with_audio = 0usize;
    for stem in STEMS {
        let path = dir.join(format!("{stem}.bik"));
        let bik = read_bik(&path);
        let summary = bik.summary();
        // 25 fps in all seven, and the length is frames / fps - the same instrument the
        // transcode acceptance uses.
        assert_eq!(summary.fps_numerator, 25, "{stem}");
        assert_eq!(summary.fps_denominator, 1, "{stem}");
        assert!(
            (summary.duration_seconds - summary.frames as f64 / 25.0).abs() < 1e-9,
            "{stem}: {} s against {} frames",
            summary.duration_seconds,
            summary.frames
        );
        assert!(
            summary.width.is_multiple_of(2) && summary.height.is_multiple_of(2),
            "{stem}"
        );
        // `extro2` is the only 640x480 file; everything else is 720x576.
        let expected_side = if stem == "extro2" {
            (640, 480)
        } else {
            (720, 576)
        };
        assert_eq!(
            (summary.width, summary.height),
            expected_side,
            "{stem}: {}",
            summary.line()
        );
        // `credits` is the only cutscene with no audio track.
        assert_eq!(
            summary.audio,
            stem != "credits",
            "{stem}: {}",
            summary.line()
        );
        if summary.audio {
            with_audio += 1;
            assert!(summary.audio_sample_rate_hz.is_some(), "{stem}");
        }
        frames += summary.frames;
        seconds += summary.duration_seconds;
    }
    assert_eq!(frames, 33_242, "total frames");
    assert!((seconds - 1_329.68).abs() < 0.005, "total length {seconds}");
    assert_eq!(with_audio, 6);
}

#[test]
#[ignore = "heavy: runs the H.264 encoder on a real cutscene, about 1 min"]
fn corpus_one_cutscene_transcodes_and_both_instruments_agree() {
    let Some(dir) = videos_dir() else {
        eprintln!("SKIP corpus_one_cutscene: SPELLFORCE_INSTALL/videos absent");
        return;
    };
    let driver = match Transcoder::locate() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("SKIP corpus_one_cutscene: {e}");
            return;
        }
    };
    // The shortest of the seven (51.92 s): the acceptance is the same property, and a gate
    // that transcodes 22 minutes of video every run would stop being run.
    let input = dir.join("intro3.bik");
    let out_dir = std::env::temp_dir().join(format!("openforce-transcode-{}", std::process::id()));
    let report = match driver.transcode(&input, &out_dir) {
        Ok(report) => report,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&out_dir);
            panic!("transcode of intro3 refused: {e}");
        }
    };

    assert_eq!(report.container.frames, 1_298);
    assert_eq!(
        (report.container.width, report.container.height),
        (720, 576)
    );
    assert!(report.container.audio);
    assert!(report.produced.video.is_some());
    assert_eq!(report.produced.audio.len(), 1);
    assert!(report.problems().is_empty(), "{:?}", report.problems());
    assert!(report.agreement().all());
    assert!(
        (report.container.duration_seconds - 51.92).abs() < 1e-9,
        "{}",
        report.container.line()
    );
    // The published tolerance is slack, not a fudge: the produced track matches to the
    // millisecond on every shipped file measured so far.
    let produced = report
        .produced
        .video
        .as_ref()
        .map(|v| v.duration_seconds)
        .unwrap_or_default();
    assert!(
        (produced - report.container.duration_seconds).abs() < 0.001,
        "produced {produced} s against container {}",
        report.container.duration_seconds
    );
    assert!(produced <= report.container.duration_seconds + DURATION_TOLERANCE_SECONDS);
    assert!(report.bytes > 0);
    assert!(report.output.is_file());
    let cleanup = std::fs::remove_dir_all(&out_dir);
    assert!(cleanup.is_ok(), "the test removes its own output directory");
}

#[test]
#[ignore = "heavy: runs the crop pass over all seven cutscenes and encodes credits, about 3 min"]
fn corpus_the_crop_pass_measures_the_documented_crops_and_credits_converts() {
    let Some(dir) = videos_dir() else {
        eprintln!("SKIP corpus_the_crop_pass: SPELLFORCE_INSTALL/videos absent");
        return;
    };
    let driver = match Transcoder::locate() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("SKIP corpus_the_crop_pass: {e}");
            return;
        }
    };

    // 1. Every crop the stage applies is the documented one (docs/spec/VIDEO-01.md, VIDEO-01-03).
    //    This is the visible outcome of the crop pass, so it is asserted rather than eyeballed:
    //    `cropdetect` writes up to 1.4 MB per movie here (twenty pipe buffers), which is exactly
    //    the volume the runner must not choke on.
    type Box4 = (u32, u32, u32, u32);
    let expected: [(&str, Option<Box4>); 7] = [
        ("credits", None),
        ("extro", Some((0, 108, 720, 360))),
        ("extro2", None),
        ("extro3", None),
        ("intro", Some((0, 88, 720, 400))),
        ("intro2", Some((0, 108, 720, 360))),
        ("intro3", Some((0, 94, 720, 388))),
    ];
    for (stem, want) in expected {
        let input = dir.join(format!("{stem}.bik"));
        let measured = match driver.measure_crop(&input) {
            Ok(crop) => crop,
            Err(e) => panic!("crop pass of {stem} refused: {e}"),
        };
        let got = measured.map(|c| (c.x, c.y, c.width, c.height));
        assert_eq!(got, want, "{stem}: the crop changed");
    }

    // 2. The movie that stalled a setup (credits, 70 MB, 5,974 cropdetect readings) converts end
    //    to end with its progress moving inside the clip.
    let input = dir.join("credits.bik");
    let out_dir = std::env::temp_dir().join(format!("openforce-credits-{}", std::process::id()));
    let fractions: std::cell::RefCell<Vec<f64>> = std::cell::RefCell::new(Vec::new());
    let report = match driver.transcode_streams_progress(
        &input,
        &out_dir,
        &std::sync::atomic::AtomicBool::new(false),
        &|f| fractions.borrow_mut().push(f),
    ) {
        Ok(report) => report,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&out_dir);
            panic!("stream transcode of credits refused: {e}");
        }
    };
    assert_eq!(report.access_units, 5_974, "credits' frame count");
    assert!(report.crop.is_none(), "a credits card has no bars");
    assert!(report.audio.is_none(), "credits carries no audio track");
    assert!(
        report.wall_seconds < 600.0,
        "credits took {} s: the crop pass is a few seconds' work",
        report.wall_seconds
    );
    assert!(
        !fractions.borrow().is_empty(),
        "ffmpeg's progress moved the caller's bar"
    );
    let fractions = fractions.into_inner();
    assert!(
        fractions.windows(2).all(|w| w[0] <= w[1]),
        "progress never goes back: {fractions:?}"
    );
    assert!(
        fractions.iter().any(|f| *f > 0.5),
        "the bar crossed the clip, not just its start: {fractions:?}"
    );
    let sidecar = out_dir.join("credits.crop");
    assert_eq!(
        std::fs::read_to_string(&sidecar).expect("the sidecar exists"),
        "none"
    );
    let cleanup = std::fs::remove_dir_all(&out_dir);
    assert!(cleanup.is_ok(), "the test removes its own output directory");
}

#[test]
#[ignore = "heavy: decodes a real cutscene stream pair, about 3 min"]
fn corpus_one_cutscene_stream_pair_decodes_to_the_container() {
    let Some(dir) = videos_dir() else {
        eprintln!("SKIP corpus_one_cutscene_stream_pair: SPELLFORCE_INSTALL/videos absent");
        return;
    };
    let driver = match Transcoder::locate() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("SKIP corpus_one_cutscene_stream_pair: {e}");
            return;
        }
    };
    let input = dir.join("intro3.bik");
    let out_dir = std::env::temp_dir().join(format!("openforce-stream-{}", std::process::id()));
    let report = match driver.transcode_streams(&input, &out_dir) {
        Ok(report) => report,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&out_dir);
            panic!("stream transcode of intro3 refused: {e}");
        }
    };

    // The cheap count ran on write, and intro3's letterbox crop was recorded.
    assert_eq!(report.access_units, 1_298);
    assert!(
        report.video.to_string_lossy().ends_with(".h264"),
        "{}",
        report.video.display()
    );
    let crop = report.crop.expect("intro3 has baked black bars");
    assert_eq!((crop.x, crop.y, crop.width, crop.height), (0, 94, 720, 388));
    let sidecar = out_dir.join("intro3.crop");
    assert_eq!(
        std::fs::read_to_string(&sidecar).expect("the sidecar exists"),
        "crop=720:388:0:94"
    );
    assert!(report.audio.is_some(), "intro3 carries an Opus track");

    // The H.264 stream decodes to the container's frame count, cropped to the picture.
    let bytes = std::fs::read(&report.video).expect("read the H.264 stream");
    assert!(
        sf_io::av1::is_h264(&bytes),
        "the stage writes Annex-B H.264"
    );
    let mut distinct = std::collections::BTreeSet::new();
    let decoded = sf_io::h264::decode_stream(&bytes, |frame| {
        distinct.insert(frame.hash);
        Ok(())
    })
    .expect("the stream decodes");
    assert_eq!(decoded.frames, 1_298);
    assert_eq!(decoded.access_units, 1_298);
    assert_eq!((decoded.width, decoded.height), (720, 388));
    // intro3 opens and closes on the same black card, so first and last agree; the stream is a
    // movie because its pictures differ from each other.
    assert!(distinct.len() > 1, "the decoded pictures are all identical");
    // Determinism: the same stream decodes to the same hash chain.
    let again = sf_io::h264::decode_stream(&bytes, |_| Ok(())).expect("the second decode");
    assert_eq!(decoded, again, "two decodes must agree");

    let cleanup = std::fs::remove_dir_all(&out_dir);
    assert!(cleanup.is_ok(), "the test removes its own output directory");
}

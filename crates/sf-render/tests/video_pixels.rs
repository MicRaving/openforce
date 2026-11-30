// SPDX-License-Identifier: GPL-3.0-or-later
//! The intro cutscene decodes to real pixels (M-A L7).
//!
//! The synthetic tests pin the CPU colour conversion; the corpus test runs the whole chain the
//! game uses - `.bik` -> ffmpeg -> H.264 Annex-B -> openh264 -> RGBA - on `intro3.bik` and
//! checks the
//! frame count, the (cropped) size and that the picture is not flat. It skips (loudly) without
//! the install or without ffmpeg. The frame it writes lives under the target directory only.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_io::bik::Bik;
use sf_io::bik_transcode::Transcoder;
use sf_render::video::{decode_stream, YuvFrame};
use std::path::PathBuf;

#[test]
fn letterbox_keeps_aspect_and_converts_studio_swing() {
    // 4x2 picture, studio white on the left half and studio black on the right.
    let y = vec![235, 235, 16, 16, 235, 235, 16, 16];
    let u = vec![128; 2];
    let v = vec![128; 2];
    let frame = YuvFrame::new(4, 2, y, u, v).expect("frame");
    // An 8x8 canvas: the picture fits 8x4, centred with two black rows above and below.
    let out = frame.to_letterboxed_rgba(8, 8);
    assert_eq!((out.width, out.height), (8, 8));
    let px = |x: usize, y: usize| out.rgba8[(y * 8 + x) * 4..(y * 8 + x) * 4 + 4].to_vec();
    assert_eq!(px(0, 0), vec![0, 0, 0, 255], "the bar is black");
    assert_eq!(
        px(0, 2),
        vec![255, 255, 255, 255],
        "studio white expands to full white"
    );
    assert_eq!(
        px(7, 3),
        vec![0, 0, 0, 255],
        "studio black expands to black"
    );
    assert_eq!(px(3, 7), vec![0, 0, 0, 255], "the lower bar is black");
}

#[test]
fn zero_canvas_does_not_panic() {
    let frame = YuvFrame::new(2, 2, vec![16; 4], vec![128], vec![128]).expect("frame");
    let out = frame.to_letterboxed_rgba(0, 5);
    assert!(out.rgba8.is_empty());
}

#[test]
#[ignore = "heavy: decodes the intro3 cutscene to pixels, 1.5-3 min"]
fn intro3_decodes_to_pixels() {
    let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from) else {
        eprintln!("skip: SPELLFORCE_INSTALL is not set");
        return;
    };
    let input = install.join("videos").join("intro3.bik");
    if !input.is_file() {
        eprintln!("skip: {} is absent", input.display());
        return;
    }
    let Ok(transcoder) = Transcoder::locate() else {
        eprintln!("skip: no ffmpeg (SPELLFORCE_FFMPEG or PATH)");
        return;
    };
    let out_dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("video_pixels");
    let report = transcoder
        .transcode_streams(&input, &out_dir)
        .expect("transcode");
    let bytes = std::fs::read(&report.video).expect("read stream");
    let container = Bik::parse(&std::fs::read(&input).expect("read bik"))
        .expect("bik")
        .summary();

    let mut sampled: Option<YuvFrame> = None;
    let mut means = Vec::new();
    let decoded = decode_stream(&bytes, |frame| {
        if frame.index % 100 == 0 {
            means.push(frame.picture.mean_luma());
        }
        if frame.index == 649 {
            sampled = Some(frame.picture);
        }
        Ok(())
    })
    .expect("decode");
    assert_eq!(decoded.frames as usize, container.frames);
    let expected = report
        .crop
        .map(|c| (c.width, c.height))
        .unwrap_or((container.width, container.height));
    assert_eq!(
        (decoded.width, decoded.height),
        expected,
        "the picture is the container's frame with its baked bars cropped"
    );
    assert!(
        means.windows(2).any(|w| w[0] != w[1]),
        "the stream is a still"
    );

    let picture = sampled.expect("frame 649");
    let rgba = picture.to_letterboxed_rgba(picture.width, picture.height);
    let reds: Vec<u8> = rgba.rgba8.as_chunks::<4>().0.iter().map(|p| p[0]).collect();
    let lo = reds.iter().min().copied().unwrap_or(0);
    let hi = reds.iter().max().copied().unwrap_or(0);
    let mean = reds.iter().map(|&r| f64::from(r)).sum::<f64>() / reds.len() as f64;
    assert!(hi - lo > 100, "the picture is flat: red range {lo}..{hi}");
    assert!(mean > 8.0, "the picture is black: mean red {mean}");
    let mut seen = std::collections::BTreeSet::new();
    for p in rgba.rgba8.as_chunks::<4>().0 {
        seen.insert([p[0], p[1], p[2]]);
    }
    assert!(seen.len() > 1_000, "only {} distinct colours", seen.len());
    let png = out_dir.join("intro3_frame649.png");
    sf_render::capture::write_png(&png, &rgba).expect("png");
    eprintln!("frame 649 written to {}", png.display());
}

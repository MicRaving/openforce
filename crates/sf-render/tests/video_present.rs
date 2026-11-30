// SPDX-License-Identifier: GPL-3.0-or-later
//! The cutscene video presenter: a picture is drawn, a black picture stays black, and the two
//! decoders agree on every frame.
//!
//! The stream here is **synthetic** (encoded by the sanctioned decoder's own sibling encoder),
//! so the suite needs no corpus and commits no game data. The real cutscenes are exercised by
//! `apps/sfkit/tests/video_play.rs`, which has the installation.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::gpu::GpuContext;
use sf_render::video::{
    captured_mean_luma, decode_stream, run_video_bounded, VideoCaptureRequest, VideoFrame,
    VideoPresenter, VideoRunRequest, YuvFrame, VIDEO_CAPTURE_SCHEMA,
};
use std::path::PathBuf;

/// A synthetic Annex-B stream: the first picture is studio black, the rest are bright.
///
/// Encoded by `openh264`'s own encoder, so no game-derived bitstream is committed.
fn synthetic(frames: usize) -> Vec<u8> {
    use openh264::encoder::Encoder;
    use openh264::formats::YUVBuffer;
    let (width, height) = (64usize, 48usize);
    let mut encoder = Encoder::new().unwrap();
    let mut out = Vec::new();
    for index in 0..frames {
        let luma = if index == 0 { 16u8 } else { 235u8 };
        let mut yuv = vec![128u8; 3 * width * height / 2];
        for slot in yuv.iter_mut().take(width * height) {
            *slot = luma;
        }
        let buffer = YUVBuffer::from_vec(yuv, width, height);
        let bitstream = encoder.encode(&buffer).unwrap();
        out.extend_from_slice(&bitstream.to_vec());
    }
    out
}

/// Decode a synthetic stream into its pictures.
fn pictures(bytes: &[u8]) -> Vec<VideoFrame> {
    let mut frames = Vec::new();
    decode_stream(bytes, |frame| {
        frames.push(frame);
        Ok(())
    })
    .unwrap();
    frames
}

/// The drawn value of a source pixel, computed on the host: the same BT.601 conversion the
/// shader performs, in the display-referred bytes an sRGB target stores.
fn expected_rgb(picture: &YuvFrame, x: usize, y: usize) -> [u8; 3] {
    let width = picture.width as usize;
    let chroma_width = picture.chroma_width() as usize;
    let luma = picture.y[y * width + x];
    let cb = picture.u[(y / 2) * chroma_width + (x / 2)];
    let cr = picture.v[(y / 2) * chroma_width + (x / 2)];
    sf_render::bt601_limited_rgb(luma, cb, cr).map(|c| (c * 255.0).round() as u8)
}

/// The largest per-channel difference between the drawn frame and the decoded picture.
fn worst_channel_difference(drawn: &sf_render::GpuFrame, picture: &YuvFrame) -> i32 {
    let width = picture.width as usize;
    let mut worst = 0i32;
    for (index, pixel) in drawn.rgba8.as_chunks::<4>().0.iter().enumerate() {
        let x = index % width;
        let y = index / width;
        let want = expected_rgb(picture, x, y);
        for channel in 0..3 {
            let got = i32::from(pixel[channel]);
            worst = worst.max((got - i32::from(want[channel])).abs());
        }
    }
    worst
}

/// **The teeth.** A mid-stream picture is drawn and is not black; the black picture is drawn and
/// is black; and the two are far enough apart that the test can tell them apart.
#[test]
fn a_mid_stream_frame_renders_non_black_and_the_black_frame_renders_black() {
    let bytes = synthetic(4);
    let frames = pictures(&bytes);
    assert_eq!(frames.len(), 4, "the synthetic stream has four pictures");

    let Some(context) = GpuContext::create().unwrap() else {
        eprintln!("SKIP: no wgpu adapter on this machine");
        return;
    };
    let mut presenter = VideoPresenter::for_capture(&context).unwrap();

    let black = presenter.capture(&frames[0].picture).unwrap();
    let bright = presenter.capture(&frames[2].picture).unwrap();

    let black_luma = captured_mean_luma(&black);
    let bright_luma = captured_mean_luma(&bright);
    println!(
        "drawn frame 0 luma {black_luma:.4}, frame 2 luma {bright_luma:.4} on {}",
        context.description()
    );
    assert!(
        black_luma < 0.05,
        "the black picture must draw black, drew {black_luma}"
    );
    assert!(
        bright_luma > 0.5,
        "the mid-stream picture must not be black, drew {bright_luma}"
    );
    assert!(
        bright_luma - black_luma > 0.5,
        "the control cannot tell the two pictures apart: {black_luma} vs {bright_luma}"
    );
}

/// The drawn pixels are the decoded picture, not merely "something bright": every channel of
/// every pixel is within two of the host-side expectation.
#[test]
fn the_drawn_frame_is_the_decoded_frame_pixel_by_pixel() {
    let bytes = synthetic(3);
    let frames = pictures(&bytes);
    let Some(context) = GpuContext::create().unwrap() else {
        eprintln!("SKIP: no wgpu adapter on this machine");
        return;
    };
    let mut presenter = VideoPresenter::for_capture(&context).unwrap();
    for index in [0usize, 2] {
        let picture = &frames[index].picture;
        let drawn = presenter.capture(picture).unwrap();
        assert_eq!(drawn.width, picture.width);
        assert_eq!(drawn.height, picture.height);
        let worst = worst_channel_difference(&drawn, picture);
        println!("frame {index}: the worst channel difference is {worst}/255");
        assert!(
            worst <= 2,
            "frame {index} differs from the picture by {worst}/255"
        );
    }
}

/// The two decoders must not drift: `sf_io`'s reader (the format authority) and the presenter's
/// decoder must hash every frame the same way.
#[test]
fn the_two_decoders_agree_on_every_frame_hash() {
    let bytes = synthetic(5);
    let mut reader_hashes = Vec::new();
    let reader = sf_io::h264::decode_stream(&bytes, |frame| {
        reader_hashes.push(frame.hash);
        Ok(())
    })
    .unwrap();
    let mut presenter_hashes = Vec::new();
    let presenter = decode_stream(&bytes, |frame| {
        presenter_hashes.push(frame.picture.hash());
        Ok(())
    })
    .unwrap();
    assert_eq!(reader.frames, presenter.frames);
    assert_eq!(
        reader_hashes, presenter_hashes,
        "the frame hashes must agree"
    );
    assert_eq!(
        reader.hash_chain, presenter.hash_chain,
        "the chain must agree"
    );
    assert_eq!(reader.first_hash, presenter.first_hash);
    assert_eq!(reader.last_hash, presenter.last_hash);
}

/// A paced run presents every frame of the stream, at the cadence, and says how far it drifted.
#[test]
fn a_paced_run_presents_every_frame_and_reports_its_drift() {
    let bytes = synthetic(4);
    let (sender, receiver) = std::sync::mpsc::channel::<VideoFrame>();
    let producer = std::thread::spawn(move || {
        // The consumer may stop early - with no wgpu adapter it skips and drops the receiver -
        // so a finished send ends the producer quietly, as in the capture test below.
        decode_stream(&bytes, |frame| {
            let _ = sender.send(frame);
            Ok(())
        })
        .unwrap();
    });
    let mut request = VideoRunRequest::new(receiver, 25.0, 4);
    request.limit = Some(4);
    let report = run_video_bounded(request).unwrap();
    producer.join().unwrap();
    if let Some(reason) = &report.skip_reason {
        println!("skip: {reason}");
        assert!(
            reason.contains("adapter"),
            "a skip must name the adapter: {reason}"
        );
        return;
    }
    println!(
        "paced run: {} frames in {:.3} s, position {:.3} s, drift {:.4} s ({:.3} frames)",
        report.frames_presented,
        report.wall_seconds,
        report.stream_position_seconds,
        report.drift_seconds,
        report.drift_frames
    );
    assert_eq!(report.frames_presented, 4, "every frame must be presented");
    // Wall-clock drift depends on machine load (parallel builds and tests), so it is printed
    // above, not asserted; `drift_within` has deterministic unit tests.
}

/// The capture names the frame it holds, and its hash-derived signature.
#[test]
fn a_capture_names_the_frame_and_its_signature() {
    let bytes = synthetic(3);
    let frames = pictures(&bytes);
    let Some(context) = GpuContext::create().unwrap() else {
        eprintln!("SKIP: no wgpu adapter on this machine");
        return;
    };
    let mut presenter = VideoPresenter::for_capture(&context).unwrap();
    let dir = std::env::temp_dir().join(format!("sf-render-video-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let image_path: PathBuf = dir.join("frame.png");
    let metadata_path: PathBuf = dir.join("frame.json");

    let picture = &frames[1].picture;
    let drawn = presenter.capture(picture).unwrap();
    let metadata = sf_render::video::VideoCaptureMetadata {
        schema: VIDEO_CAPTURE_SCHEMA.to_string(),
        frame_index: 1,
        source_hash: format!("{:016x}", picture.hash()),
        captured_mean_luma: captured_mean_luma(&drawn),
        decoded_mean_luma: picture.mean_luma(),
        resolution: [drawn.width, drawn.height],
        backend: "wgpu".to_string(),
        adapter: context.description(),
        image: "frame.png".to_string(),
        build: "test".to_string(),
        presented_at_seconds: 0.04,
    };
    let result =
        sf_render::video::write_video_capture(&drawn, &metadata, &image_path, &metadata_path)
            .unwrap();
    assert!(result.image_path.is_file(), "the image must exist");
    assert!(result.metadata_path.is_file(), "the sidecar must exist");
    let text = std::fs::read_to_string(&result.metadata_path).unwrap();
    assert!(text.contains(VIDEO_CAPTURE_SCHEMA), "{text}");
    assert!(text.contains("\"frame_index\": 1"), "{text}");
    assert!(
        text.contains(&format!("{:016x}", picture.hash())),
        "the sidecar must name the frame's signature: {text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The frame the capture names is the frame the report names: the run's capture request and the
/// capture that comes back agree on the index.
#[test]
fn the_capture_request_and_the_capture_agree_on_the_frame_index() {
    let bytes = synthetic(3);
    let (sender, receiver) = std::sync::mpsc::channel::<VideoFrame>();
    let producer = std::thread::spawn(move || {
        decode_stream(&bytes, |frame| {
            let _ = sender.send(frame);
            Ok(())
        })
        .unwrap();
    });
    let dir = std::env::temp_dir().join(format!("sf-render-video-run-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let mut request = VideoRunRequest::new(receiver, 25.0, 3);
    request.capture = Some(VideoCaptureRequest {
        image_path: dir.join("frame.png"),
        metadata_path: dir.join("frame.json"),
        frame_index: 1,
        build: "test".to_string(),
    });
    let report = run_video_bounded(request).unwrap();
    producer.join().unwrap();
    if let Some(reason) = &report.skip_reason {
        println!("skip: {reason}");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    assert_eq!(report.captured_frame_index, Some(1));
    let capture = report.capture.expect("a capture was requested");
    assert_eq!(capture.metadata.frame_index, 1);
    assert!(capture.image_path.is_file(), "the image must exist");
    assert!(
        capture.metadata.captured_mean_luma > 0.5,
        "the captured mid-stream frame must not be black"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The windowed run refuses by name when it is not on the main thread: `winit` panics when an
/// event loop is created off it, and a panic is not a refusal.
#[test]
fn the_windowed_run_refuses_off_the_main_thread_by_name() {
    assert!(
        !sf_render::video::on_main_thread(),
        "a test body runs on a worker thread"
    );
    let (_sender, receiver) = std::sync::mpsc::channel::<VideoFrame>();
    let request = VideoRunRequest::new(receiver, 25.0, 0);
    let err = sf_render::video::run_video_windowed(request)
        .unwrap_err()
        .to_string();
    assert!(err.contains("main thread"), "{err}");
}

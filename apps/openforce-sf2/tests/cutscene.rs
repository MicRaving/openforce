// SPDX-License-Identifier: GPL-3.0-or-later
//! The cutscene camera headless (`SF2-CUT-CAMERA`, `SF2-CUT-STILL`, `SF2-CUT-HANDOVER`).
//!
//! The install test reads the opening's first take (`CS_A_01_Take06`) out of the Gold install and
//! compares the built renderer camera with the file's own samples at 0, 5 and 10 s. The builder
//! tests need no install (they are in `openforce_sf2::cutscene`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::float_cmp
)]

use std::path::PathBuf;

use openforce_sf2::boot::Install;
use openforce_sf2::cutscene::camera_of;
use sf2_game::cutscene::ListedTake;
use sf2_pak::products::Campaign;
use sf_render::Vec3;

/// The first take of P301's opening, as the file layer completes a `CameraTakeAddToTrack` path.
const TAKE: &str = "base/map/campaign/p301_iron_fields/camera/CS_A_01_Take06.tak";

fn installed() -> bool {
    let found = std::env::var_os("SPELLFORCE2_INSTALL")
        .map(PathBuf::from)
        .is_some_and(|p| p.is_dir());
    if !found {
        eprintln!("skipped: set SPELLFORCE2_INSTALL");
    }
    found
}

fn close(a: f32, b: f32, tolerance: f32) -> bool {
    (a - b).abs() <= tolerance
}

#[test]
fn the_built_camera_is_the_take_file_at_0_5_and_10_seconds() {
    if !installed() {
        return;
    }
    let install = Install::open(None, Campaign::ShadowWars).expect("the Gold install mounts");
    let bytes = install.read(TAKE).expect("the take is in the install");
    let take = ListedTake::parse("CS_A_01_Take06", &bytes).expect("the take parses");
    // The take lasts as long as its source track (`SF2-CUT-TAKEDUR`), the file's last key.
    assert_eq!(take.duration(), 10.0);

    // A still camera keeps the client's projection (`SF2-CUT-STILL`); every sample below has a
    // field of view of its own, so the fallback never shows.
    let still_fov = 55.0;
    for seconds in [0.0, 5.0, 10.0] {
        let sample = take.camera_at(seconds).expect("both tracks carry keys");
        let built = camera_of(&sample, still_fov);
        assert!(close(built.eye.x, sample.position[0] as f32, 1e-4), "0x");
        assert!(close(built.eye.y, sample.position[1] as f32, 1e-4), "y");
        assert!(close(built.eye.z, sample.position[2] as f32, 1e-4), "z");
        assert!(
            close(built.target.x, sample.look_at[0] as f32, 1e-4),
            "look x"
        );
        assert!(
            close(built.target.y, sample.look_at[1] as f32, 1e-4),
            "look y"
        );
        assert!(
            close(built.target.z, sample.look_at[2] as f32, 1e-4),
            "look z"
        );
        assert!(
            close(built.fov_y_degrees, (sample.fov as f32).to_degrees(), 1e-3),
            "the take's vertical field of view at {seconds} s: {}",
            built.fov_y_degrees
        );
        // Every p301 take carries UpVector 0, so the picture stands upright.
        assert!(
            (built.up - Vec3::Y).length() < 1e-5,
            "upright at {seconds} s: {:?}",
            built.up
        );
        assert!(built.validate().is_ok(), "{built:?}");
    }

    // The file's own numbers, not only the reader's: at 0 s the first source key (174.554,
    // 20.820, 323.876) and the first target key (175.635, 20.392, 326.642), `(x, height, z)` with
    // y up (`SF2-CUT-TAKE-SPACE`).
    let first = camera_of(&take.camera_at(0.0).unwrap(), still_fov);
    assert!(close(first.eye.x, 174.554, 0.01), "{:?}", first.eye);
    assert!(close(first.eye.y, 20.820, 0.01), "{:?}", first.eye);
    assert!(close(first.eye.z, 323.876, 0.01), "{:?}", first.eye);
    assert!(close(first.target.x, 175.635, 0.01), "{:?}", first.target);
    assert!(close(first.target.z, 326.642, 0.01), "{:?}", first.target);
    assert!(close(first.fov_y_degrees, 45.8366, 0.01), "{first:?}");

    // The shot moves: the eye at 5 s and at 10 s is elsewhere, so the sampled camera is the
    // clock's and not the first key held.
    let at = |seconds: f64| camera_of(&take.camera_at(seconds).unwrap(), still_fov);
    let (a, b, c) = (at(0.0), at(5.0), at(10.0));
    assert!(
        (a.eye - b.eye).length() > 1.0,
        "{:?} then {:?}",
        a.eye,
        b.eye
    );
    assert!(
        (b.eye - c.eye).length() > 1.0,
        "{:?} then {:?}",
        b.eye,
        c.eye
    );
}

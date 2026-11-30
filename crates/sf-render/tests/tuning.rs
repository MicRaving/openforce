// SPDX-License-Identifier: GPL-3.0-or-later
//! A tuning file reaches the camera (round 47, `docs/MODS.md` 6).
//!
//! This is the proof that a moved constant is really read from the config and not still a `const`:
//! the same camera type, with a layer installed, uses the file's numbers. It runs in its own process
//! (an integration test), because the installed set is process-wide.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use sf_config::{camera, Config, Layer};
use std::path::Path;

fn install(text: &str) -> sf_config::Resolution {
    let resolution =
        sf_config::resolve(&[Layer::of_user(Path::new("tuning.conf"), text.to_string())]);
    assert!(
        resolution.diagnostics.is_empty(),
        "{:?}",
        resolution.diagnostics
    );
    sf_config::install(resolution.config.clone());
    resolution
}

/// The installed set is process-wide while the tests of one binary run in parallel threads, so the
/// tests that look at a changed value take turns.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// The zoom table and the start step come from the file.
#[test]
fn the_camera_reads_the_zoom_table_and_the_start_step() {
    let _guard = serial();
    install(
        "camera.zoom_distance = 10, 20, 30, 40\n\
         camera.default_zoom_step = 0\n",
    );
    let cam = sf_render::std_camera::StdCamera::at_cell(4, 8);
    assert_eq!(cam.step, 0);
    assert!((cam.distance - 10.0).abs() < 1e-4, "{}", cam.distance);
    // Step 0's pitch is still the registry default (-27 degrees).
    assert!((cam.pitch - (-27.0f32).to_radians()).abs() < 1e-5);

    // The previous step's distance is the one the scroll speed interpolates from.
    let mut wide = sf_render::std_camera::StdCamera::at_cell(4, 8);
    wide.distance = 40.0;
    let speed = wide.scroll_speed();
    assert!((speed - 1.5).abs() < 1e-4, "{speed}");
    sf_config::clear();
}

/// The easing time constant is read per update, so a file changes the feel without a code change.
#[test]
fn the_easing_uses_the_files_time_constant() {
    let _guard = serial();
    install("camera.ease_seconds = 0.6\ncamera.default_zoom_step = 0\ncamera.zoom_distance = 10, 20, 30, 40\n");
    let mut cam = sf_render::std_camera::StdCamera::at_cell(0, 0);
    cam.distance = 40.0;
    // t = 0.6 / (0.6 + 0.6) = 0.5: halfway from 40 to the step's 10.
    cam.update(0.6);
    assert!((cam.distance - 25.0).abs() < 1e-3, "{}", cam.distance);
    sf_config::clear();
}

/// A value that is not in the registry cannot reach the camera, and the default stays.
#[test]
fn a_bad_line_leaves_the_default_in_place() {
    let _guard = serial();
    let resolution = sf_config::resolve(&[Layer::of_user(
        Path::new("tuning.conf"),
        "camera.zoom_distanc = 1, 2, 3, 4\n".to_string(),
    )]);
    assert_eq!(resolution.diagnostics.len(), 1);
    sf_config::install(resolution.config);
    let cam = sf_render::std_camera::StdCamera::at_cell(0, 0);
    assert_eq!(cam.step, 2);
    assert!((cam.distance - 45.0).abs() < 1e-4);
    sf_config::clear();
    // With nothing installed the reads are the registry defaults again.
    assert_eq!(
        Config::defaults().f32_array::<4>(camera::ZOOM_DISTANCE),
        Some([15.0, 30.0, 45.0, 45.0])
    );
}

/// The weather's snow rate is read from the file too: the same clock, twice the cover.
#[test]
fn the_weather_reads_the_snow_rate() {
    let _guard = serial();
    install("weather.snow_accum_rate = 0.020\n");
    let mut state = sf_render::weather::State::new(
        sf_render::weather::Climate::from_grounds(&[("snow", 1.0)], 1.0),
        3,
        0.0,
        Vec::new(),
    );
    state.tick(10.0);
    state.set(sf_render::weather::WeatherKind::Snow, 10.0, 3600.0);
    let mut now = 10.0;
    for _ in 0..4 {
        now += 5.0;
        state.tick(now);
    }
    // Twenty sim seconds of snow at 0.02 a second: about 0.4, against the default's 0.2.
    let cover = state.mix(now).ground_cover;
    assert!(cover > 0.3, "the cover is {cover}");
    assert!(cover <= 0.45 + 1e-4, "the cap still holds: {cover}");
    sf_config::clear();
}

/// The Modern light reads its keys (round 47, second pass): a bigger sun gain brightens the
/// directed light at noon by the same ratio, and the exposure cap follows its key.
#[test]
fn the_modern_light_reads_the_installed_gains() {
    let _guard = serial();
    let (plain, _) = sf_render::lighting::SceneLight::at_day_fraction_mode(
        0.5,
        sf_render::lighting::LightingMode::Modern,
    );
    install("light.sun_gain = 3.0\nlight.map_cap = 2.5\n");
    let (boosted, _) = sf_render::lighting::SceneLight::at_day_fraction_mode(
        0.5,
        sf_render::lighting::LightingMode::Modern,
    );
    assert_eq!(boosted.exposure()[0], 2.5);
    let ratio = boosted.directed[0] / plain.directed[0].max(1e-6);
    assert!((ratio - 1.5).abs() < 1e-3, "the sun gain ratio is {ratio}");
    sf_config::clear();
}

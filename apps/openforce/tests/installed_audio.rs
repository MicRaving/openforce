// SPDX-License-Identifier: GPL-3.0-or-later
//! The installed layout's sound (audio17): the setup's `audio.ofpak` mounted the way
//! `Shell::start_sound` mounts it must decode to audible PCM and every bus must reach the mixer's
//! output. Runs only with `OPENFORCE_INSTALLED_DIR` set to a setup-made game folder (no corpus, no
//! loose `sound/`); skipped otherwise.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use sf_io::vfs::Vfs;
use sf_sound::{CueKind, MusicEvent, MusicState, SoundConfig, SoundSystem, VfsLoader};

fn installed() -> Option<PathBuf> {
    std::env::var_os("OPENFORCE_INSTALLED_DIR").map(PathBuf::from)
}

fn rms(a: &[f32]) -> f64 {
    let sum: f64 = a.iter().map(|s| f64::from(*s) * f64::from(*s)).sum();
    (sum / a.len().max(1) as f64).sqrt()
}

/// The sound system the way the shell builds it from an installed folder.
fn installed_system(dir: &Path) -> SoundSystem {
    let mut vfs = Vfs::new();
    let mut paks: Vec<PathBuf> = std::fs::read_dir(dir.join("pak"))
        .map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    paks.retain(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")));
    sf_render::art::sort_paks(&mut paks);
    for pak in paks {
        vfs.add_pak("", &pak).expect("pak mounts");
    }
    vfs.add_directory("script", &dir.join("script")).ok();
    let library = sf_sound::load_stream_library(&vfs, sf_audio::ScriptFlags::platinum())
        .expect("stream library");
    let gd = sf_assets::GamedataDir::at(dir);
    sf_assets::gamedata::mount_folder_pack(&mut vfs, &gd, "audio", "")
        .expect("audio pack present")
        .expect("audio pack mounts");
    if std::env::var_os("OPENFORCE_DEVICE_PROBE").is_some() {
        return SoundSystem::with_device(
            SoundConfig::default(),
            Box::new(VfsLoader::new(vfs)),
            library,
        )
        .expect("device sound");
    }
    SoundSystem::offline(
        SoundConfig::default(),
        Box::new(VfsLoader::new(vfs)),
        library,
    )
    .expect("offline sound")
}

/// Does a second stream, opened a while after the first, keep being pulled?
#[test]
fn control_a_second_stream_is_pulled() {
    let (Some(dir), Some(_)) = (installed(), std::env::var_os("OPENFORCE_DEVICE_PROBE")) else {
        return;
    };
    let first = installed_system(&dir);
    std::thread::sleep(Duration::from_millis(1500));
    eprintln!("first after 1.5 s: {:?}", first.device_report());
    let second = installed_system(&dir);
    for i in 0..6 {
        std::thread::sleep(Duration::from_millis(500));
        eprintln!(
            "t={}ms first {:?} second {:?}",
            (i + 1) * 500,
            first.device_report().map(|r| r.callbacks),
            second.device_report().map(|r| r.callbacks)
        );
    }
}

/// Control: the video path's sink on the same device drains its queue (silence only).
#[test]
fn control_the_video_sink_is_pulled() {
    if std::env::var_os("OPENFORCE_DEVICE_PROBE").is_none() {
        return;
    }
    let format = sf_audio::OutputFormat::new(48_000, 2).expect("format");
    let mut sink = sf_audio::device::open(format).expect("sink");
    sink.write(&vec![0i16; 48_000 * 2 * 3]).expect("write");
    for i in 0..8 {
        std::thread::sleep(Duration::from_millis(250));
        eprintln!(
            "sink t={}ms queued {:?}",
            (i + 1) * 250,
            sink.queued_frames()
        );
    }
}

/// With a real output device (`OPENFORCE_DEVICE_PROBE=1`): the music reaches the device callback
/// at a non-zero level. The master gain is turned down so the check is nearly inaudible.
#[test]
fn the_device_is_fed_music_from_the_installed_layout() {
    let (Some(dir), Some(_)) = (installed(), std::env::var_os("OPENFORCE_DEVICE_PROBE")) else {
        return;
    };
    let mut sound = installed_system(&dir);
    sound.set_master_volume(0.03);
    sound.set_music_state(MusicState {
        game_running: true,
        map: Some("map\\campaign\\000_greyfell.map".into()),
        ..MusicState::default()
    });
    sound.push_music_event(MusicEvent::PlatformEntered);
    for i in 0..160 {
        sound.update(Duration::from_millis(50));
        std::thread::sleep(Duration::from_millis(50));
        if i % 10 == 0 {
            eprintln!(
                "t={:.1}s {:?} track {:?} voices {}",
                f64::from(i) * 0.05,
                sound.device_report(),
                sound.current_track(),
                sound.voice_count()
            );
        }
    }
    let report = sound.device_report().expect("a device system");
    eprintln!("device: {report:?}, track {:?}", sound.current_track());
    assert!(report.callbacks > 10, "the device never pulled the mixer");
    assert!(
        report.peak > 0.001,
        "the device was fed silence: {report:?}"
    );
}

/// Render `seconds` of audio in 100 ms steps (the director runs between), returning the RMS.
fn run(sound: &mut SoundSystem, seconds: f32) -> f64 {
    let frames = (sound.sample_rate() / 10) as usize;
    let mut all: Vec<f32> = Vec::new();
    for _ in 0..(seconds * 10.0) as usize {
        sound.update(Duration::from_millis(100));
        let mut out = vec![0.0f32; frames * 2];
        sound.render(&mut out);
        all.extend(out);
    }
    rms(&all)
}

#[test]
fn probe_installed_pack() {
    let Some(dir) = installed() else {
        return;
    };
    let mut sound = installed_system(&dir);
    // Effects: a UI sample (a pak .wav), a speech line (pack .opus).
    let id = sound.play_ui(sf_sound::UiCue::Click).expect("click");
    let sfx = run(&mut sound, 0.5);
    eprintln!("ui click voice {id:?}: rms {sfx:.5}");
    sound
        .play_cue(CueKind::Speech, "cutrohengrf001")
        .expect("speech");
    let speech = run(&mut sound, 1.0);
    eprintln!("speech: rms {speech:.5}");
    // Ambience: the grass wind.
    let env = sound.play_env_one_shot("atmo_grass_loop_wind", 1.0, 0.0);
    let amb = run(&mut sound, 1.0);
    eprintln!("ambience {env:?}: rms {amb:.5}");
    // Music: as `set_game_music` starts it.
    sound.set_music_state(MusicState {
        game_running: true,
        map: Some("map\\campaign\\000_greyfell.map".into()),
        ..MusicState::default()
    });
    sound.push_music_event(MusicEvent::PlatformEntered);
    let music = run(&mut sound, 6.0);
    eprintln!(
        "music: track {:?} rms {music:.5}, voices {}",
        sound.current_track(),
        sound.voice_count()
    );
    assert!(sfx > 1e-4 && speech > 1e-4, "effects/speech silent");
    assert!(amb > 1e-4, "ambience silent");
    assert!(music > 1e-4, "music silent");
    // Focus lost and regained: silent in between, every bus back after, nothing dropped.
    let voices = sound.voice_count();
    sound.set_master_volume(0.0);
    run(&mut sound, 0.2); // the gain ramp
    let away = run(&mut sound, 1.0);
    sound.set_master_volume(1.0);
    let back = run(&mut sound, 2.0);
    eprintln!("away rms {away:.6}, back rms {back:.5}");
    assert!(away < 1e-4, "audible while the window is unfocused");
    assert!(back > 1e-4, "silent after the focus came back");
    assert!(
        sound.voice_count() >= voices.saturating_sub(1),
        "voices dropped"
    );
}

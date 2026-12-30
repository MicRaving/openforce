// SPDX-License-Identifier: GPL-3.0-or-later
//! Each family's event hook plays the cue the data names, recorded by a test loader.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::sync::{Arc, Mutex};

use sf_audio::decode::AudioFormat;
use sf_audio::{DecodedAudio, ScriptFlags};
use sf_core::error::{Error, ErrorKind, R};
use sf_sound::{
    CueKind, CueLoader, CueTable, SoundConfig, SoundSystem, StreamLibrary, UiCue, Vec3, WorkCue,
};

/// The `(kind, name)` pairs a loader was asked for.
type Seen = Arc<Mutex<Vec<(CueKind, String)>>>;

/// Returns a short tone for any cue and records `(kind, name)`.
struct Recorder {
    seen: Seen,
    fail: Option<&'static str>,
}

impl CueLoader for Recorder {
    fn load(&mut self, kind: CueKind, name: &str) -> R<DecodedAudio> {
        self.seen.lock().unwrap().push((kind, name.to_string()));
        if self.fail == Some(name) {
            return Err(Error::new(ErrorKind::Io).context(format!("no {name}")));
        }
        let frames = 200u32;
        let mut raw = Vec::with_capacity(frames as usize * 2);
        for i in 0..frames {
            let s: i16 = if (i / 4).is_multiple_of(2) {
                8000
            } else {
                -8000
            };
            raw.extend_from_slice(&s.to_le_bytes());
        }
        Ok(DecodedAudio {
            format: AudioFormat::Wav,
            sample_rate: 8_000,
            channels: 1,
            frames: u64::from(frames),
            skipped_bytes: 0,
            raw,
        })
    }
}

fn system(fail: Option<&'static str>) -> (SoundSystem, Seen) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let library = StreamLibrary::from_scripts("", "", ScriptFlags::platinum()).unwrap();
    let sys = SoundSystem::offline(
        SoundConfig::default(),
        Box::new(Recorder {
            seen: Arc::clone(&seen),
            fail,
        }),
        library,
    )
    .unwrap();
    (sys, seen)
}

const SCRIPT: &str = r#"
local Data = {
    work_cut_tree = {File = {"work_cut_tree_cutter_01"}, Volume=0.7, FallOffMin=7, FallOffMax=150},
    spell_cast_fire = {File = "spell_cast_fire", Length = 100},
    spell_hit_fireball = {File = "spell_hit_fireball", Volume=1},
    step_normal = {File = {"step_normal_01"}, Volume=0.7, FallOffMin=4, FallOffMax=60},
    object_torch = {File = {"object_torch_loop_01"}, Volume=0.5, FallOffMin=1, FallOffMax=10},
    silence_only = {File = {"dummy_silence"}, Volume=1},
}
"#;

#[test]
fn ui_work_spell_step_and_loops_play_the_script_names() {
    let (mut s, seen) = system(None);
    let table = CueTable::from_script(SCRIPT);
    let at = Vec3::new(1.0, 0.0, 2.0);
    s.play_ui(UiCue::Click).unwrap();
    s.play_work(&table, WorkCue::CutTree, at).unwrap();
    s.play_spell(&table, "spell_cast_fire", at).unwrap();
    s.play_spell(&table, "spell_hit_fireball", at).unwrap();
    let step = sf_sound::variety::step_cue(&table, "figure_npc_orc", false, None).unwrap();
    s.play_step(&table, &step, at).unwrap();
    s.play_place_loop(&table, "object_torch", at).unwrap();
    s.play_env_one_shot("atmo_grass_loop_wind", 1.0, 0.0)
        .unwrap();
    let names: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|(kind, name)| format!("{}:{name}", kind.label()))
        .collect();
    assert_eq!(
        names,
        [
            "ui:ui_default_click.wav",
            "sample:work_cut_tree_cutter_01",
            "sample:spell_cast_fire",
            "sample:spell_hit_fireball",
            "sample:step_normal_01",
            "sample:object_torch_loop_01",
            "environment:atmo_grass_loop_wind",
        ]
    );
    // A silent cue asks for no voice at all.
    assert!(s
        .play_script_cue(&table, "silence_only", at, false)
        .unwrap()
        .is_none());
}

/// The engine's cue-file pick (`SndPlayDrw`'s `random(getn(File))`) is a uniform draw over the
/// list: every entry comes up about as often. A rotation (ours before) could never show this
/// shape - a counter whose stride shares a factor with the list's length visits only part of it.
#[test]
fn a_cue_file_is_a_uniform_random_draw_over_the_list() {
    let (mut s, _) = system(None);
    let mut counts = [0u32; 4];
    for _ in 0..4_000 {
        counts[s.pick_file(4)] += 1;
    }
    assert!(
        counts.iter().all(|c| (800..=1200).contains(c)),
        "a uniform draw over four entries: {counts:?}"
    );
}

/// A cue whose file the install lacks is reported by name once (SOUND-01-11). Round 25 changed
/// what the request *does*: the engine substitutes `sound\dummy_silence.wav` for a path its
/// catalogue does not hold (`0x0095BFD0`, SOUND-01-22), so the play succeeds with the substitute
/// instead of being refused. The old expectation (`play_ui(...).is_err()`) protected the skip
/// and is retired with the rule; the report-once part is unchanged.
#[test]
fn a_missing_cue_is_reported_by_name_once() {
    let (mut s, seen) = system(Some("ui_other_lootmenu.wav"));
    // The play succeeds - with the dummy silence, not with the absent file.
    assert!(s.play_ui(UiCue::MenuLootOpen).is_ok());
    assert!(s.play_ui(UiCue::MenuLootOpen).is_ok());
    assert!(seen
        .lock()
        .unwrap()
        .iter()
        .any(|(_, name)| name == "dummy_silence.wav"));
    let missing = s.missing_cues();
    assert_eq!(
        missing,
        [("ui".to_string(), "ui_other_lootmenu.wav".to_string())]
    );
    assert_eq!(s.take_missing_cues().len(), 1);
    assert!(s.missing_cues().is_empty(), "taken");
}

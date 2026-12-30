// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline (no device) behaviour of the sound system over synthetic audio.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::time::Duration;

use sf_audio::decode::AudioFormat;
use sf_audio::{DecodedAudio, MusicEvent, ScriptFlags};
use sf_core::error::R;
use sf_sound::{CueKind, CueLoader, SoundConfig, SoundSystem, StreamLibrary, Vec3};

/// Tones: a sample is half a second, a stream track twenty seconds, both at 2 kHz (the mixer
/// resamples), with a pitch taken from the name so different cues differ.
struct Tones;

impl CueLoader for Tones {
    fn load(&mut self, kind: CueKind, name: &str) -> R<DecodedAudio> {
        let rate = 2_000u32;
        let frames: u32 = if kind == CueKind::Stream {
            40_000
        } else {
            1_000
        };
        let period = 8 + (name.len() as u32 % 11);
        let mut raw = Vec::new();
        for i in 0..frames {
            let s: i16 = if (i / period).is_multiple_of(2) {
                12_000
            } else {
                -12_000
            };
            raw.extend_from_slice(&s.to_le_bytes());
        }
        Ok(DecodedAudio {
            format: AudioFormat::Wav,
            sample_rate: rate,
            channels: 1,
            frames: u64::from(frames),
            skipped_bytes: 0,
            raw,
        })
    }
}

const TYPES: &str = r#"
SndAddTrackType{Name = "MainMenu", Priority = 112, Interrupts = { "MainMenu", "Combat" }}
SndAddTrackType{Name = "Plain", Priority = 20, Interrupts = { "Combat" }}
SndAddTrackType{Name = "Combat", Priority = 115, Interrupts = { "Plain", "MainMenu" }}
"#;
const TRACKS: &str = r#"
SndAddTrack{Id = 1, File = "menu.mp3", Type = "MainMenu", Volume = 1}
SndAddTrack{Id = 2, File = "plain_world.mp3", Type = "Plain", Volume = 1}
SndAddTrack{Id = 3, File = "combat.mp3", Type = "Combat", Volume = 1}
SndDefineMapPlain{Map = "map\\x.map", OpenerId = 2, PlainId = 2}
"#;
const TRANSITIONS: &str = r#"
SndAddTransition{
    From = "menu.mp3", To = "menu.mp3",
    Effects = {
        { Type = "FadeFrom", Start = ms(0,10,0), Stop = ms(0,11,0), Volume = 0 },
        { Type = "SetVolumeTo", Volume = 0 },
        { Type = "StartTo", Start = ms(0,10,0) },
        { Type = "FadeTo", Start = ms(0,0,0), Stop = ms(0,1,0), Volume = 1 },
    }
}
SndAddTransition{
    To = "combat.mp3",
    Interrupt = 1,
    Effects = {
        { Type = "FadeFrom", Start = ms(0,0,0), Stop = ms(0,1,0), Volume = 0 },
        { Type = "SetVolumeTo", Volume = 0 },
        { Type = "StartTo", Start = ms(0,0,0) },
        { Type = "FadeTo", Start = ms(0,0,0), Stop = ms(0,1,0), Volume = 1 },
    }
}
"#;

fn library() -> StreamLibrary {
    StreamLibrary::from_scripts(
        &format!("{TYPES}\n{TRACKS}"),
        TRANSITIONS,
        ScriptFlags::platinum(),
    )
    .unwrap()
}

fn system() -> SoundSystem {
    SoundSystem::offline(SoundConfig::default(), Box::new(Tones), library()).unwrap()
}

/// FNV-1a over the samples' bits.
fn hash(samples: &[f32]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for s in samples {
        for b in s.to_bits().to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x100_0000_01b3);
        }
    }
    h
}

fn script() -> Vec<f32> {
    let mut s = system();
    s.set_listener_pose(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0))
        .unwrap();
    let mut out = Vec::new();
    let mut block = vec![0.0f32; 2 * 4410];
    let ambience = s
        .play_cue_at_with(
            CueKind::Environment,
            "atmo_water_loop_01",
            Vec3::new(10.0, 0.0, 5.0),
            sf_sound::CueSpatial::new(0.6, 2.0, 25.0).unwrap(),
            true,
        )
        .unwrap();
    for step in 0..40 {
        match step {
            2 => {
                s.play_cue(CueKind::Ui, "click").unwrap();
            }
            5 => {
                s.play_cue_at(CueKind::Sample, "sword_hit", Vec3::new(-6.0, 0.0, 3.0))
                    .unwrap();
            }
            8 => s.move_voice(ambience, Vec3::new(-10.0, 0.0, 5.0)),
            12 => s
                .set_listener_pose(Vec3::new(3.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0))
                .unwrap(),
            _ => {}
        }
        s.update(Duration::from_millis(100));
        s.render(&mut block);
        out.extend_from_slice(&block);
    }
    out
}

#[test]
fn a_fixed_script_mixes_to_identical_bits() {
    let a = script();
    let b = script();
    assert_eq!(a.len(), b.len());
    assert_eq!(hash(&a), hash(&b));
    assert!(a.iter().any(|s| s.abs() > 0.01), "the script is audible");
    assert!(a.iter().all(|s| s.abs() <= 1.0));
}

fn energy(block: &[f32]) -> (f32, f32) {
    block
        .chunks(2)
        .fold((0.0, 0.0), |(l, r), f| (l + f[0] * f[0], r + f[1] * f[1]))
}

/// `CAppSound::PlayDrw` (`0x005BE530`) builds a 3-D sample with the cue's own `Atmo` flag, and
/// `CreateSample3D(path, atmo)` takes the ambience scale (`VolumeAtmo`) for `atmo == 1`, the
/// effects one otherwise - the value at **creation**, so a later option change does not reach a
/// sample already built (`SOUND-01-32`).
#[test]
fn an_atmo_cue_takes_the_ambience_scale_at_creation() {
    let script = r#"
local Data = {
	water = {File = "water_loop", Volume=0.6, FallOffMin=2, FallOffMax=25, Atmo=1},
	battle_hit_1hsword = {File = "sword_hit", Volume=1, FallOffMin=15, FallOffMax=100},
}
"#;
    let table = sf_sound::CueTable::from_script(script);
    let mut s = system();
    s.set_listener_pose(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0))
        .unwrap();
    s.set_env_volume(0.5);
    s.set_sfx_volume(1.0);
    let water = s
        .play_script_cue(&table, "water", Vec3::new(2.0, 0.0, 1.0), true)
        .unwrap()
        .expect("the water cue plays");
    assert_eq!(s.voice_bus(water), Some(sf_sound::Bus::Env));
    assert_eq!(s.voice_channel(water), Some(0.5), "the atmo scale now");
    let hit = s
        .play_script_cue(
            &table,
            "battle_hit_1hsword",
            Vec3::new(2.0, 0.0, 1.0),
            false,
        )
        .unwrap()
        .expect("the hit cue plays");
    assert_eq!(s.voice_bus(hit), Some(sf_sound::Bus::Sfx));
    assert_eq!(s.voice_channel(hit), Some(1.0), "the effects scale");
    // The option moves: the built samples keep their scales, the next one takes the new value.
    s.set_env_volume(0.25);
    s.set_sfx_volume(0.5);
    assert_eq!(s.voice_channel(water), Some(0.5));
    assert_eq!(s.voice_channel(hit), Some(1.0));
    s.stop(water);
    let next = s
        .play_script_cue(&table, "water", Vec3::new(2.0, 0.0, 1.0), true)
        .unwrap()
        .expect("a second water cue plays");
    assert_eq!(s.voice_channel(next), Some(0.25));
}

/// `0x00953F10`'s same-sound lock: two plays of one cue file reach the mixer with the same key, so
/// in one frame the farther one is dropped; the next frame lets it through (`SOUND-01-31`).
#[test]
fn a_farther_play_of_one_cue_file_waits_a_frame() {
    let table = sf_sound::CueTable::from_script(
        r#"local Data = { step = {File = "step_normal", Volume=0.7, FallOffMin=5, FallOffMax=60} }"#,
    );
    let mut s = system();
    s.set_listener_pose(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0))
        .unwrap();
    let first = s
        .play_script_cue(&table, "step", Vec3::new(4.0, 0.0, 0.0), false)
        .unwrap()
        .expect("the first step plays");
    let second = s
        .play_script_cue(&table, "step", Vec3::new(5.0, 0.0, 0.0), false)
        .unwrap()
        .expect("the second play is answered with the silent sentinel");
    assert!(s.is_playing(first));
    assert!(!s.is_playing(second), "farther in the same frame");
    assert_eq!(s.voice_stats().suppressed, 1);
    s.update(std::time::Duration::from_millis(16));
    let next = s
        .play_script_cue(&table, "step", Vec3::new(5.0, 0.0, 0.0), false)
        .unwrap()
        .expect("the next frame's play");
    assert!(s.is_playing(next));
    // Past its own FallOffMax the cue is not played at all.
    let far = s
        .play_script_cue(&table, "step", Vec3::new(61.0, 0.0, 0.0), false)
        .unwrap()
        .expect("the far play is answered");
    assert!(!s.is_playing(far));
    assert_eq!(s.voice_stats().inaudible, 1);
}

#[test]
fn a_cue_to_the_right_is_heard_on_the_right_and_a_far_one_not_at_all() {
    let mut s = system();
    s.set_listener_pose(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0))
        .unwrap();
    let mut block = vec![0.0f32; 2 * 500];
    let id = s
        .play_cue_at(CueKind::Sample, "step", Vec3::new(8.0, 0.0, 0.0))
        .unwrap();
    s.render(&mut block);
    let (l, r) = energy(&block);
    assert!(r > l * 4.0, "right {r} left {l}");
    // Beyond the default FallOffMax of 100 the source is silent.
    s.move_voice(id, Vec3::new(500.0, 0.0, 0.0));
    let mut settle = vec![0.0f32; 2 * 4000];
    s.render(&mut settle);
    let far = s
        .play_cue_at(CueKind::Sample, "step2", Vec3::new(0.0, 0.0, 400.0))
        .unwrap();
    let _ = far;
    s.render(&mut block);
    let (l, r) = energy(&block);
    assert!(l + r < 1e-6, "silent beyond FallOffMax: {l} {r}");
}

#[test]
fn the_main_menu_track_starts_and_loops_by_self_transition_with_a_cross_fade() {
    let mut s = system();
    let mut block = vec![0.0f32; 2 * 4410 / 2]; // 50 ms
    let mut max_voices = 0;
    let mut heard_after_end = false;
    for step in 0..(25 * 20) {
        s.update(Duration::from_millis(50));
        s.render(&mut block);
        max_voices = max_voices.max(s.voice_count());
        if step > 21 * 20 && block.iter().any(|v| v.abs() > 0.001) {
            heard_after_end = true;
        }
    }
    assert_eq!(s.current_track(), Some(1));
    assert_eq!(
        max_voices, 2,
        "old and new track overlap during the cross-fade"
    );
    assert!(
        heard_after_end,
        "the track is still playing after its 20 s file ended"
    );
}

#[test]
fn combat_interrupts_the_plain_track_and_the_old_track_fades_out() {
    let mut s = system();
    {
        let st = s.music_state_mut();
        st.game_running = true;
        st.map = Some("map\\x.map".to_string());
    }
    let mut block = vec![0.0f32; 2 * 4410 / 2];
    for _ in 0..40 {
        s.update(Duration::from_millis(50));
        s.render(&mut block);
    }
    assert_eq!(s.current_track(), Some(2));
    s.music_state_mut().combat_track = Some(3);
    s.push_music_event(MusicEvent::PlatformEntered);
    for _ in 0..80 {
        s.update(Duration::from_millis(50));
        s.render(&mut block);
    }
    assert_eq!(s.current_track(), Some(3));
    assert_eq!(s.voice_count(), 1, "the plain track faded out and stopped");
}

/// Region music (`SndSetAvatarPosition` -> `SndGetLocationTrack`, SOUND-01-28): feeding the
/// avatar's cell inside a `SndDefineLocationTrack` circle makes the director play the
/// region's opener; the +10-cell hysteresis keeps the region while its own track plays,
/// and leaving every circle clears it. Here the circle is centre (100, 100), radius 20,
/// opener 4, loop 5, on `map\x.map`.
#[test]
fn the_avatar_position_starts_the_region_track() {
    let script = format!(
        "{TYPES}\n{TRACKS}\n{}",
        r#"
SndAddTrackType{Name = "Location", Priority = 90, Interrupts = { "Plain" }}
SndAddTrack{Id = 4, File = "region_opener.mp3", Type = "Location", Volume = 1}
SndAddTrack{Id = 5, File = "region_loop.mp3", Type = "Location", Volume = 1}
SndDefineLocationTrack{Map = "map\\x.map", X = 100, Y = 100, Radius = 20, OpenerId = 4, LoopId = 5}
"#
    );
    let lib = StreamLibrary::from_scripts(&script, TRANSITIONS, ScriptFlags::platinum()).unwrap();
    let mut s = SoundSystem::offline(SoundConfig::default(), Box::new(Tones), lib).unwrap();
    {
        let st = s.music_state_mut();
        st.game_running = true;
        st.map = Some("map\\x.map".to_string());
    }
    assert_eq!(s.music_region(), None, "no avatar position fed yet");

    s.set_avatar_position(500, 500);
    assert_eq!(s.music_region(), None, "outside every region");

    s.set_avatar_position(100, 100);
    assert_eq!(
        s.music_region(),
        Some((4, 5)),
        "the avatar stands in the region"
    );
    let mut block = vec![0.0f32; 2 * 4410 / 2];
    for _ in 0..40 {
        s.update(Duration::from_millis(50));
        s.render(&mut block);
    }
    assert_eq!(
        s.current_track(),
        Some(4),
        "the region's opener starts (Location outranks Plain)"
    );

    // 25 cells from the centre: past the plain radius (20), inside the grown one (20 + 10).
    s.set_avatar_position(125, 100);
    assert_eq!(
        s.music_region(),
        Some((4, 5)),
        "the hysteresis keeps the region 25 cells out while its opener plays"
    );
    s.set_avatar_position(135, 100);
    assert_eq!(
        s.music_region(),
        None,
        "35 cells out is past even the grown radius (20 + 10)"
    );
}

/// Records which voice bank each avatar line was read from.
struct Banks(std::sync::Arc<std::sync::Mutex<Vec<bool>>>);

impl CueLoader for Banks {
    fn load(&mut self, kind: CueKind, name: &str) -> R<DecodedAudio> {
        Tones.load(kind, name)
    }

    fn load_pc(&mut self, female: bool, name: &str) -> R<DecodedAudio> {
        self.0.lock().unwrap().push(female);
        Tones.load(CueKind::SpeechPc, name)
    }
}

#[test]
fn the_avatars_lines_come_from_the_bank_of_its_sex() {
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut s = SoundSystem::offline(
        SoundConfig::default(),
        Box::new(Banks(asked.clone())),
        library(),
    )
    .unwrap();
    // Male until told, then each sex has its own cache entry.
    s.play_cue(CueKind::SpeechPc, "darius001PC").unwrap();
    s.set_pc_female(true);
    s.play_cue(CueKind::SpeechPc, "darius001PC").unwrap();
    s.set_pc_female(false);
    s.play_cue(CueKind::SpeechPc, "darius001PC").unwrap();
    assert_eq!(*asked.lock().unwrap(), vec![false, true]);
}

/// A loader that serves the tones but refuses every name with `missing` in it, like an install
/// that does not ship the file a script names.
struct Gaps;

impl CueLoader for Gaps {
    fn load(&mut self, kind: CueKind, name: &str) -> R<DecodedAudio> {
        if name.contains("missing") && !name.contains("dummy_silence") {
            return Err(sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                .context(format!("no such file: {name}")));
        }
        Tones.load(kind, name)
    }
}

fn gap_system() -> SoundSystem {
    SoundSystem::offline(SoundConfig::default(), Box::new(Gaps), library()).unwrap()
}

/// `0x0095BFD0`: a file the install does not hold plays `sound\dummy_silence.wav` instead of
/// nothing, and the substitute is one cache entry shared by every absent name; the absent name is
/// still reported once (SOUND-01-11).
#[test]
fn a_missing_sample_plays_the_dummy_silence() {
    let mut s = gap_system();
    s.set_listener_pose(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0))
        .unwrap();
    // The absent sample plays (rather than being refused) and is reported by name.
    s.play_cue(CueKind::Sample, "missing_battle_cue_01")
        .expect("the substitute plays");
    s.play_cue(CueKind::Sample, "missing_other_02")
        .expect("the same substitute plays");
    let missing = s.missing_cues();
    assert!(
        missing
            .iter()
            .any(|(kind, name)| kind == "sample" && name == "missing_battle_cue_01"),
        "{missing:?}"
    );
    assert!(
        missing.iter().any(|(_, name)| name == "missing_other_02"),
        "{missing:?}"
    );
    // One shared substitute entry: two absent names, one cached clip (the substitute itself).
    let (clips, _, _, _) = s.cache_stats();
    assert_eq!(clips, 1, "the dummy_silence entry is shared");
    // A real cue is cached on its own.
    s.play_cue(CueKind::Sample, "battle_hit_1hsword").unwrap();
    let (clips, _, _, _) = s.cache_stats();
    assert_eq!(clips, 2);
}

/// The cache trims to its byte budget by evicting the least recently **used** entry
/// (`0x0095BE80`, the smallest last-use count at `+0x24`), not the oldest inserted.
#[test]
fn the_sample_cache_evicts_the_least_recently_used_over_its_budget() {
    let mut s = gap_system();
    s.set_listener_pose(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0))
        .unwrap();
    // Each tone is 1,000 mono i16 frames = 2,000 bytes; a 5,000-byte budget holds two.
    s.set_sample_cache_bytes(5_000);
    s.play_cue(CueKind::Sample, "cue_a").unwrap();
    s.play_cue(CueKind::Sample, "cue_b").unwrap();
    let (clips, used, hits, loads) = s.cache_stats();
    assert_eq!((clips, used, hits, loads), (2, 4_000, 0, 2));
    // Touch `cue_a`, so `cue_b` is the least recently used, then add `cue_c`.
    s.play_cue(CueKind::Sample, "cue_a").unwrap();
    let (_, _, hits, _) = s.cache_stats();
    assert_eq!(hits, 1);
    s.play_cue(CueKind::Sample, "cue_c").unwrap();
    let (clips, used, hits, loads) = s.cache_stats();
    assert_eq!((clips, used, hits, loads), (2, 4_000, 1, 3));
    // `cue_b` went; `cue_a` stayed (a hit restarts a file's load).
    s.play_cue(CueKind::Sample, "cue_a").unwrap();
    let (_, _, hits, _) = s.cache_stats();
    assert_eq!(hits, 2, "cue_a was still cached");
    s.play_cue(CueKind::Sample, "cue_b").unwrap();
    let (_, _, _, loads) = s.cache_stats();
    assert_eq!(loads, 4, "cue_b is loaded again");
    // A budget of zero keeps no clip at all.
    s.set_sample_cache_bytes(0);
    let (clips, used, _, _) = s.cache_stats();
    assert_eq!((clips, used), (0, 0));
}

/// Item 7 of sound216 (SOUND-01-55): the order clicks answer once a click, so a player who gives a
/// hundred orders a minute hears each one at its own level, never a sum; and what is asked for in
/// one instant fills the engine's 2-D pool at most (`0x00954E40`).
#[test]
fn a_hundred_clicks_a_minute_are_no_louder_than_one() {
    use sf_sound::UiCue;
    let peak = |out: &[f32]| out.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    let rate = system().sample_rate() as usize;
    // Six tenths of a second apart, as a hundred clicks a minute are.
    let mut out = vec![0.0f32; rate * 6 / 10 * 2];
    let mut one = system();
    one.play_ui(UiCue::GotoSuccess).unwrap();
    one.render(&mut out);
    let single = peak(&out);
    assert!(single > 0.0);
    let mut many = system();
    let mut loudest = 0.0f32;
    for _ in 0..100 {
        many.play_ui(UiCue::GotoSuccess).unwrap();
        out.fill(0.0);
        many.render(&mut out);
        loudest = loudest.max(peak(&out));
    }
    assert!(
        loudest <= single + 1e-4,
        "a hundred clicks peak at {loudest}, one at {single}"
    );
    let mut burst = system();
    let played = (0..100)
        .filter(|_| burst.play_ui(UiCue::GotoSuccess).is_ok())
        .count();
    assert_eq!(played, burst.flat_voice_cap(), "a full pool drops the rest");
}

/// SOUND-01-53: a moment told to the music while a piece still decodes is not lost. The opener
/// of a map that waits for its cutscene depends on it: that end falls into the first seconds.
#[test]
fn a_moment_told_while_a_piece_decodes_is_heard_afterwards() {
    use sf_sound::music::{Director, MusicIo, StartSpec, TrackLoad};
    use sf_sound::{MusicState, VoiceId};
    struct Slow {
        ready: bool,
        started: Vec<u32>,
        voices: SoundSystem,
    }
    impl MusicIo for Slow {
        fn track_length_ms(&mut self, _: u32, _: &str) -> Option<i64> {
            Some(600_000)
        }
        fn track_load(&mut self, _: u32, _: &str) -> TrackLoad {
            if self.ready {
                TrackLoad::Ready(600_000)
            } else {
                TrackLoad::Pending
            }
        }
        fn start(&mut self, spec: &StartSpec) -> Option<VoiceId> {
            self.started.push(spec.track);
            self.voices.play_cue(CueKind::Sample, "voice").ok()
        }
        fn fade(&mut self, _: VoiceId, _: i64, _: i64, _: f32, _: bool) {}
        fn is_playing(&self, _: VoiceId) -> bool {
            true
        }
    }
    const WAITING: &str = r#"
SndAddTrackType{Name = "PlatformOpener", Priority = 114, Interrupts = { "PlatformPlain" }}
SndAddTrackType{Name = "PlatformPlain", Priority = 20, Interrupts = {}}
SndAddTrack{Id = 1, File = "opener.mp3", Type = "PlatformOpener", Volume = 1}
SndAddTrack{Id = 2, File = "plain.mp3", Type = "PlatformPlain", Volume = 1}
SndDefineMapPlain{Map = "map\\x.map", OpenerId = 1, PlainId = 2, OpenerWaitForCutscene = 1}
"#;
    let library = StreamLibrary::from_scripts(WAITING, "", ScriptFlags::platinum()).unwrap();
    let mut director = Director::new(library, 1);
    *director.state_mut() = MusicState {
        game_running: true,
        map: Some("map\\x.map".into()),
        events: vec![MusicEvent::PlatformEntered],
        ..MusicState::default()
    };
    let mut io = Slow {
        ready: false,
        started: Vec::new(),
        voices: system(),
    };
    director.update(0, &mut io);
    // The cutscene is over (or was skipped) while the plain piece still decodes.
    director.state_mut().events.push(MusicEvent::CutsceneEnded);
    director.update(100, &mut io);
    assert!(io.started.is_empty());
    io.ready = true;
    for step in 2..200i64 {
        director.update(step * 100, &mut io);
    }
    assert_eq!(io.started, [2, 1], "the plain piece, then the opener");
}

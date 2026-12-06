// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus test for the music (`docs/spec/SF2-AUDIO.md`, `SF2-AUDIO-MUSIC-*`): every Gold map's
//! chunk-1011 zones read, the measured census and slot roles hold, every track a zone names
//! resolves in the install, the p405 record's two layers are the measured ones, the install's
//! cross-fade table carries the read durations, and a walk over p301 yields a track sequence whose
//! every change fades by the table's own value.
//!
//! Without `SPELLFORCE2_INSTALL` the tests report that they skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf2_audio::bus::read_cross_fade_durations;
use sf2_audio::music::{self, Director, Fighting, Frame, Music};
use sf2_audio::{SoundCategory, SoundPath};
use sf2_map::Map;

const P301: &str = "base\\map\\campaign\\p301_iron_fields.map";
const P405: &str = "addon1\\map\\campaign\\p405_the_city_ship.map";

fn gold() -> Option<sf2_pak::Mount> {
    let install = common::install()?;
    Some(common::mount(&install))
}

fn read(mount: &sf2_pak::Mount, key: &str) -> Map {
    let bytes = mount.read(key).unwrap_or_else(|e| panic!("{key}: {e}"));
    Map::parse(&bytes).unwrap_or_else(|e| panic!("{key}: {e}"))
}

fn maps(mount: &sf2_pak::Mount) -> Vec<String> {
    mount
        .keys()
        .into_iter()
        .filter(|key| key.to_ascii_lowercase().ends_with(".map"))
        .map(str::to_string)
        .collect()
}

/// The four-slot shape of one zone, as the census in the report classifies it: `S` the short
/// silence filler, `s` the long one, `T` a real track and `-` an empty slot.
fn shape(tracks: &[String]) -> String {
    tracks
        .iter()
        .map(|track| {
            let path = SoundPath::new(track.as_str()).key();
            if path.is_empty() {
                '-'
            } else if path.ends_with("aa_silence_short.mp3") {
                'S'
            } else if path.ends_with("aa_silence.mp3") {
                's'
            } else {
                'T'
            }
        })
        .collect()
}

/// The measured zone census over Gold's 112 distinct maps: 39 carry a zone list, 203 records in
/// all, every record eight slots long, the slot patterns of the report, the layer probability on
/// four values, and every track a record names present in the install.
#[test]
fn every_music_zone_of_the_gold_install_reads() {
    let Some(mount) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let keys = maps(&mount);
    assert_eq!(keys.len(), 112, "the Gold install's distinct maps");
    let present: std::collections::BTreeSet<String> =
        mount.keys().into_iter().map(str::to_string).collect();

    let mut records = 0usize;
    let mut with_zones = 0usize;
    let mut patterns = std::collections::BTreeMap::<String, usize>::new();
    let mut probabilities = std::collections::BTreeMap::<u32, usize>::new();
    let mut equal_layers = 0usize;
    let mut empty_openings = 0usize;
    let mut tracks = std::collections::BTreeSet::<String>::new();
    let mut missing = std::collections::BTreeSet::<String>::new();

    for key in &keys {
        let map = read(&mount, key);
        let music = Music::read(&map).unwrap_or_else(|e| panic!("{key}: {e}"));
        assert!(
            !music.plain().is_empty(),
            "{key}: the world record names no plain track"
        );
        if !music.zones().is_empty() {
            with_zones += 1;
        }
        for zone in music.zones() {
            records += 1;
            let slots = zone.tracks();
            assert_eq!(slots.len(), 8, "{key}: a record is eight slots long");
            let pattern = shape(slots);
            *patterns.entry(pattern.clone()).or_default() += 1;
            if pattern
                .as_bytes()
                .iter()
                .enumerate()
                .all(|(at, slot)| (at % 2 == 1) || matches!(*slot, b'-' | b'S' | b's'))
            {
                empty_openings += 1;
            }
            let probability = zone.times().get(2).copied().unwrap_or(0.0);
            *probabilities
                .entry((probability * 100.0).round() as u32)
                .or_default() += 1;
            if slots.get(..4) == slots.get(4..) {
                equal_layers += 1;
            }
            for track in slots.iter().filter(|track| !track.is_empty()) {
                let path = SoundPath::new(track.as_str()).key();
                if !present.contains(&path) {
                    missing.insert(path.clone());
                }
                tracks.insert(path);
            }
        }
    }

    eprintln!(
        "maps: {}, with zones: {}, records: {}, distinct tracks: {}, probabilities: {:?}",
        keys.len(),
        with_zones,
        records,
        tracks.len(),
        probabilities
    );
    for (pattern, count) in &patterns {
        eprintln!("  {pattern} {count}");
    }
    assert_eq!(records, 203, "the corpus carries 203 music zones");
    assert_eq!(with_zones, 39, "39 maps carry a zone list");
    assert_eq!(
        patterns.get("STSTSTST").copied().unwrap_or(0),
        88,
        "the most common pattern"
    );
    assert_eq!(patterns.get("TTTTTTTT").copied().unwrap_or(0), 37);
    assert_eq!(patterns.get("SsSsSsSs").copied().unwrap_or(0), 16);
    assert_eq!(patterns.get("-T-T-T-T").copied().unwrap_or(0), 5);
    assert_eq!(
        equal_layers, 165,
        "165 records name the same four tracks twice"
    );
    assert!(
        empty_openings >= 119,
        "the openings are usually the silence filler"
    );
    assert_eq!(probabilities.get(&50).copied().unwrap_or(0), 161);
    assert_eq!(probabilities.get(&25).copied().unwrap_or(0), 17);
    assert_eq!(probabilities.get(&100).copied().unwrap_or(0), 14);
    assert_eq!(probabilities.get(&75).copied().unwrap_or(0), 4);
    assert_eq!(tracks.len(), 46, "46 distinct tracks are used by zones");
    assert!(missing.is_empty(), "dangling zone tracks: {missing:?}");
}

/// The p405 City Ship record the report measured: its first layer plays the location track, the
/// second the silence pair, and both pairs are identical (the window spans the whole day).
#[test]
fn the_p405_zone_names_the_measured_layers() {
    let Some(mount) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let map = read(&mount, P405);
    let music = Music::read(&map).expect("p405's music");
    let zone = music
        .zones()
        .iter()
        .find(|zone| {
            music::slots(zone.tracks(), music::Layer::First, music::Pair::Def)
                .1
                .ends_with("sf2_location_fireforge.mp3")
        })
        .expect("the fireforge record");
    let times = zone.times();
    assert_eq!(times[0], 0.0);
    assert_eq!(times[1], 1.0);
    assert_eq!(times[2], 0.5);
    let first = music::slots(zone.tracks(), music::Layer::First, music::Pair::Def);
    assert!(first.0.ends_with("aa_silence_short.mp3"), "{first:?}");
    assert!(first.1.ends_with("sf2_location_fireforge.mp3"), "{first:?}");
    assert_eq!(
        first,
        music::slots(zone.tracks(), music::Layer::First, music::Pair::Alt),
        "the whole-day window gives both pairs the same tracks"
    );
    let second = music::slots(zone.tracks(), music::Layer::Second, music::Pair::Def);
    assert!(second.0.ends_with("aa_silence_short.mp3"), "{second:?}");
    assert!(second.1.ends_with("aa_silence.mp3"), "{second:?}");
    // The layer rule: a draw below the probability takes the second (silence) layer.
    assert_eq!(music::layer_of(0.5, 0), music::Layer::Second);
    assert_eq!(music::layer_of(0.5, 50), music::Layer::First);
}

/// The install's table carries the durations the music changes fade with
/// (`base/sound/crossfadedurationtable.xml`, `SF2-AUDIO-XFADE`).
#[test]
fn the_install_table_carries_the_music_durations() {
    let Some(mount) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let bytes = mount
        .read("base/sound/crossfadedurationtable.xml")
        .expect("the music cross-fade table");
    let table = read_cross_fade_durations(&bytes).expect("the table reads");
    assert_eq!(table.default_ms, Some(2000));
    for (category, millis) in [
        (SoundCategory::Battle, 1000u32),
        (SoundCategory::CutScene, 1500),
        (SoundCategory::Location, 1500),
        (SoundCategory::Opening, 1500),
        (SoundCategory::UiMenu, 2500),
        (SoundCategory::Night, 5000),
    ] {
        assert_eq!(table.fade_ms(&category), Some(millis), "{category:?}");
    }
}

/// The walk the brief asks for: p301's own zone layout, a fixed draw sequence and noon; the
/// sequence of tracks is deterministic, crosses more than one zone, and every change a director
/// makes fades by the install table's value (a stop by the manager's 3000 ms).
#[test]
fn the_p301_walk_yields_a_track_sequence_that_fades_by_the_table() {
    let Some(mount) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let map = read(&mount, P301);
    let music = Music::read(&map).expect("p301's music");
    assert_eq!(music.zones().len(), 8, "p301's music zone census");
    assert_eq!(
        music.plain(),
        "base/sound/00_music/sf2_plain_in_oblivion.mp3"
    );
    let bytes = mount
        .read("base/sound/crossfadedurationtable.xml")
        .expect("the table");
    let table = read_cross_fade_durations(&bytes).expect("the table reads");

    // The listener visits every zone's record position, then stands well outside the map (no
    // zone hits, the world's own track).
    let mut walk: Vec<[f32; 3]> = music
        .zones()
        .iter()
        .map(|zone| zone.positioned().position())
        .collect();
    walk.push([2000.0, 20.0, 2000.0]);
    walk.push([2000.0, 20.0, -2000.0]);

    let mut sequence = Vec::<String>::new();
    let mut changes = Vec::new();
    let mut director = Director::new();
    for (step, spot) in walk.iter().enumerate() {
        let draw = (step as u32).wrapping_mul(7_919);
        let selection = music.select(*spot, 12.0 / 24.0, draw);
        if sequence.last() != Some(&selection.lead().to_string()) {
            sequence.push(selection.lead().to_string());
        }
        let frame = Frame {
            now: step as f64,
            selection: &selection,
            fighting: Fighting::None,
            death: None,
            scene: None,
            addon: true,
            draw,
            table: &table,
            speaking: false,
        };
        if let Some(change) = director.tick(&frame) {
            changes.push(change);
        }
    }
    eprintln!("12:00: {}", sequence.join(" -> "));
    assert!(!changes.is_empty(), "the walk starts tracks");
    assert!(
        sequence.len() >= 3,
        "the walk crosses zone edges: {sequence:?}"
    );
    let real = sequence
        .iter()
        .filter(|track| !track.ends_with("aa_silence.mp3"))
        .filter(|track| !track.ends_with("aa_silence_short.mp3"))
        .count();
    assert!(
        real >= 2,
        "the walk plays more than one real track: {sequence:?}"
    );
    assert!(
        sequence
            .iter()
            .any(|track| track.ends_with("sf2_plain_in_oblivion.mp3")),
        "outside every zone the map's own track plays: {sequence:?}"
    );
    for change in &changes {
        match change.track.as_deref() {
            Some(track) => {
                let want = table
                    .fade_ms(&change.category)
                    .expect("the table names the category");
                assert_eq!(change.fade_ms, want, "{track}");
                assert!(!change.one_shot);
            }
            None => assert_eq!(change.fade_ms, music::STOP_FADE_MS),
        }
    }

    // Deterministic: the same walk and draws give the same list.
    let mut again = Vec::new();
    for (step, spot) in walk.iter().enumerate() {
        let selection = music.select(*spot, 12.0 / 24.0, (step as u32).wrapping_mul(7_919));
        if again.last() != Some(&selection.lead().to_string()) {
            again.push(selection.lead().to_string());
        }
    }
    assert_eq!(sequence, again);

    // At night the map is silent away from a zone (`src: 0x007832A0`), and the director stops.
    let night = music.select([2000.0, 20.0, 2000.0], 23.0 / 24.0, 0);
    assert!(night.zone.is_none());
    assert!(night.is_silent(), "no world track after 21:00");
    let stop = director
        .tick(&Frame {
            now: 100.0,
            selection: &night,
            fighting: Fighting::None,
            death: None,
            scene: None,
            addon: true,
            draw: 0,
            table: &table,
            speaking: false,
        })
        .expect("the night stops the map's track");
    assert_eq!(stop.track, None);
    assert_eq!(stop.fade_ms, music::STOP_FADE_MS);
}

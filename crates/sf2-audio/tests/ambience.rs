// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus test for the ambient zones (`docs/spec/SF2-AUDIO.md`, `SF2-AUDIO-ATMO-ZONE`): every map
//! of the Gold install reads through [`sf2_audio::Ambience`], the 1,209 records and their span
//! census hold, every set a zone names resolves in the install's `SoundLibrary`, and a listener
//! walk over P301's own zone layout gives the day and night set sequence.
//!
//! Without `SPELLFORCE2_INSTALL` the tests report that they skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf2_audio::{Ambience, SoundLibrary};
use sf2_map::Map;
use sf2_pak::{Installs, Product, ProductMount};

const P301: &str = "base\\map\\campaign\\p301_iron_fields.map";

fn gold() -> Option<ProductMount> {
    let raw = std::env::var_os("SPELLFORCE2_INSTALL")?;
    if raw.is_empty() {
        return None;
    }
    let installs = Installs::from_env();
    installs.open(Product::Gold).ok()
}

fn maps(mount: &sf2_pak::Mount) -> Vec<String> {
    mount
        .keys()
        .into_iter()
        .filter(|key| key.to_ascii_lowercase().ends_with(".map"))
        .map(str::to_string)
        .collect()
}

fn read(mount: &sf2_pak::Mount, key: &str) -> Map {
    let bytes = mount.read(key).unwrap_or_else(|e| panic!("{key}: {e}"));
    Map::parse(&bytes).unwrap_or_else(|e| panic!("{key}: {e}"))
}

/// The measured corpus: 112 distinct maps, 1,209 atmosphere zones over the 102 that carry one,
/// the three span shapes the records use, and every named set present in the sound library.
#[test]
fn every_map_of_the_gold_install_reads_its_zones() {
    let Some(mount) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let library = SoundLibrary::read(mount.mount());
    assert!(library.failed.is_empty(), "{:?}", library.failed);

    let keys = maps(mount.mount());
    assert_eq!(keys.len(), 112, "the Gold install's distinct maps");

    let mut zones = 0usize;
    let mut with_zones = 0usize;
    let mut whole_day = 0usize;
    let mut lake_window = 0usize;
    let mut late_window = 0usize;
    let mut evening_window = 0usize;
    let mut same_pair = 0usize;
    let mut day_sets = std::collections::BTreeSet::new();
    let mut night_sets = std::collections::BTreeSet::new();
    let mut pairs = std::collections::BTreeSet::new();
    let mut unresolved = std::collections::BTreeMap::<String, usize>::new();

    for key in &keys {
        let map = read(mount.mount(), key);
        let ambience = Ambience::read(&map).unwrap_or_else(|e| panic!("{key}: {e}"));
        assert!(
            !ambience.world_day().is_empty(),
            "{key}: the world record names no day set"
        );
        assert!(
            !ambience.world_night().is_empty(),
            "{key}: the world record names no night set"
        );
        assert!(
            library.atmo(ambience.world_day()).is_some(),
            "{key}: day set {} is not in the install",
            ambience.world_day()
        );
        assert!(
            library.atmo(ambience.world_night()).is_some(),
            "{key}: night set {} is not in the install",
            ambience.world_night()
        );
        day_sets.insert(ambience.world_day().to_string());
        night_sets.insert(ambience.world_night().to_string());

        if !ambience.zones().is_empty() {
            with_zones += 1;
        }
        for zone in ambience.zones() {
            zones += 1;
            let span = zone.span();
            if span == [0.0, 1.0] {
                whole_day += 1;
            } else if (span[0] - 0.291_666_7).abs() < 1e-5 && (span[1] - 0.916_666_7).abs() < 1e-5 {
                lake_window += 1;
            } else if (span[0] - 0.416_666_7).abs() < 1e-5 && span[1] == 1.0 {
                late_window += 1;
            } else if (span[0] - 0.291_666_7).abs() < 1e-5 && (span[1] - 0.875).abs() < 1e-5 {
                evening_window += 1;
            }
            if zone.atmoset() == zone.atmoset_alternate() {
                same_pair += 1;
            }
            for set in [zone.atmoset(), zone.atmoset_alternate()] {
                if library.atmo(set).is_none() {
                    *unresolved.entry(set.to_string()).or_default() += 1;
                }
            }
            pairs.insert((
                zone.atmoset().to_string(),
                zone.atmoset_alternate().to_string(),
            ));
        }
    }

    eprintln!(
        "maps: {}, zones: {} over {}, spans (0,1): {whole_day}, lake: {lake_window}, \
         late: {late_window}, evening: {evening_window}, same pair: {same_pair}, pairs: {}, \
         day sets: {}, night sets: {}, unresolved: {unresolved:?}",
        keys.len(),
        zones,
        with_zones,
        pairs.len(),
        day_sets.len(),
        night_sets.len()
    );
    assert_eq!(zones, 1_209, "the corpus carries 1,209 atmosphere zones");
    assert_eq!(with_zones, 102, "102 maps carry a zone list");
    assert_eq!(whole_day, 713, "713 records span the whole day");
    assert_eq!(lake_window, 482, "482 records use the 07:00-22:00 window");
    assert_eq!(late_window, 13, "13 records use (0.4167, 1.0)");
    assert_eq!(evening_window, 1, "one record uses 07:00-21:00");
    assert_eq!(
        whole_day + lake_window + late_window + evening_window,
        zones,
        "every record's span is one of the four shapes"
    );
    assert_eq!(same_pair, 673, "673 records name one set twice");
    assert_eq!(pairs.len(), 43, "43 primary/alternate pairs");
    assert_eq!(day_sets.len(), 18, "18 distinct world day sets");
    assert_eq!(night_sets.len(), 17, "17 distinct world night sets");
    // One shipped typo names `00_atmoset_lake_blank.xmlxml` (p319 Crystal Forest); every other
    // reference resolves. The window reports it instead of inventing the near name.
    assert_eq!(
        unresolved,
        std::collections::BTreeMap::from([(
            "base/sound/00_atmoset_lake_blank.xmlxml".to_string(),
            1
        )]),
        "the one dangling zone set path"
    );
}

/// A listener walk over P301 Iron Fields at noon and at 23:00. The avatar's own opening stays in
/// one place, so the walk places the listener along the lake instead: it crosses the recorded zone
/// boxes and discs and the sets must change where the spans say.
#[test]
fn the_p301_walk_selects_the_lake_by_day_and_by_night() {
    let Some(mount) = gold() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let library = SoundLibrary::read(mount.mount());
    let map = read(mount.mount(), P301);
    let ambience = Ambience::read(&map).expect("P301's ambience");
    assert_eq!(ambience.zones().len(), 16, "P301's zone census");

    // The lake runs across the map's north-east: these points cross the mode-0 boxes and the
    // mode-1 discs the census measured (`target/sf2-effort/sf2audioR/zonedump.py` was the probe).
    let walk: Vec<[f32; 3]> = (0..80)
        .map(|step| {
            let t = step as f32 / 79.0;
            [60.0 + t * 520.0, 20.0, 660.0 - t * 340.0]
        })
        .collect();

    for (label, fraction, want) in [
        ("12:00", 12.0 / 24.0, "00_atmoset_lake.xml"),
        ("23:00", 23.0 / 24.0, "00_atmoset_lake_night.xml"),
    ] {
        let mut sequence: Vec<&str> = Vec::new();
        for (step, listener) in walk.iter().enumerate() {
            let draw = (step as u32).wrapping_mul(7_919);
            let selected = ambience.select(&library, *listener, fraction, draw);
            let set = selected.set;
            assert!(
                set.starts_with("base/sound/00_atmoset_") || set.starts_with("addon1/sound/"),
                "{label}: selected a non-atmosphere path {set}"
            );
            if sequence.last() != Some(&set) {
                sequence.push(set);
            }
        }
        // Two runs of the same listener walk and seed give the same list, so the walk is a replay.
        let mut again: Vec<&str> = Vec::new();
        for (step, listener) in walk.iter().enumerate() {
            let draw = (step as u32).wrapping_mul(7_919);
            let set = ambience.select(&library, *listener, fraction, draw).set;
            if again.last() != Some(&set) {
                again.push(set);
            }
        }
        assert_eq!(sequence, again, "{label}: the walk is deterministic");
        eprintln!("{label}: {}", sequence.join(" -> "));
        assert!(
            sequence.len() >= 3,
            "{label}: the walk crosses zone edges, got {sequence:?}"
        );
        assert!(
            sequence.iter().any(|set| set.ends_with(want)),
            "{label}: the walk never plays {want}: {sequence:?}"
        );
    }
}

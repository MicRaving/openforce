// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus test: every sound document of the three retail installs, when they are present.
//!
//! Without `SPELLFORCE2_INSTALL` (Gold) this test reports that it skipped; the Faith in Destiny
//! (`SPELLFORCE2_FID_INSTALL`) and Demons of the Past (`SPELLFORCE2_DOTP_INSTALL`) trees are read
//! and reported when their variables are set. Nothing is written anywhere.
//!
//! The report is the acceptance evidence of `docs/spec/SF2-AUDIO.md`:
//!
//! * per install: documents read, failed, and the ones this crate does not type;
//! * the Gold census the spec's entries state: 349 `fxSoundSet` (345 under `04_spells`), 129
//!   `characterSoundSet` (112 base + 17 add-on), 59 `atmoSet`, one `weaponSoundSet` with 16
//!   materials × 2 actions, two `acknowledgement.xml`, one `trackskipinpoints.xml`, `config.xml`
//!   and the two cross-fade tables;
//! * every variant path of every set resolved through the mount, and the dangling ones listed
//!   with their cause (Gold's 17 add-on figure sets name a `_a1` directory no install ships);
//! * spot checks of the parsed content, so a reader that silently defaults a value cannot pass.
//!
//! Run with `cargo test -p sf2-audio --test all -- --nocapture` to see the report.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{dotp_install, fid_install, install, mount};
use sf2_audio::{SoundCategory, SoundLibrary, SoundPath, VolumeKind, WeaponAction, WeaponMaterial};

/// Gold's typed document counts (SF2-AUDIO-SETS, measured; `[data]`).
const FX_SETS: usize = 349;
const FX_SETS_IN_SPELLS: usize = 345;
const FX_VARIANTS: usize = 395;
const FIGURE_SETS: usize = 129;
const FIGURE_SETS_ADDON: usize = 17;
const FIGURE_ANIMATIONS: usize = 1310;
const FIGURE_KEYFRAMES: usize = 1810;
const FIGURE_VARIANTS: usize = 7638;
const ATMO_SETS: usize = 59;
const ATMO_VARIANTS: usize = 1359;
const WEAPON_RECORDS: usize = 32;
const WEAPON_MATERIALS_WRITTEN: usize = 16;
const WEAPON_VARIANTS: usize = 165;
const ACK_FILES: usize = 2;
const ACK_SETS_PER_FILE: usize = 224;
const ACK_VARIANTS_PER_FILE: usize = 1478;
const SKIP_TRACKS: usize = 37;
/// The positive `<value>`s kept of the 174 the file writes (32 are 0 and are dropped).
const SKIP_POINTS: usize = 142;
const CROSSFADE_CATEGORIES: usize = 9;
const JOB_CROSSFADE_RECORDS: usize = 9;
/// Every `<variant>` of every set of Gold.
const ALL_VARIANTS: usize =
    FX_VARIANTS + FIGURE_VARIANTS + ATMO_VARIANTS + WEAPON_VARIANTS + 2 * ACK_VARIANTS_PER_FILE;
/// Variant records whose path no install carries (SF2-AUDIO-SETS-PATH, measured).
const DANGLING_RECORDS: usize = 328;
/// The distinct dangling paths.
const DANGLING_PATHS: usize = 82;

/// Every variant path of every set, with the document it came from.
fn all_variants(library: &SoundLibrary) -> Vec<(&str, &SoundPath)> {
    let mut out = Vec::new();
    for (path, set) in &library.fx {
        for variant in &set.variants {
            out.push((path.as_str(), &variant.path));
        }
    }
    for (path, set) in &library.figures {
        for animation in &set.animations {
            for keyframe in &animation.keyframes {
                for variant in &keyframe.variants {
                    out.push((path.as_str(), &variant.path));
                }
            }
        }
    }
    for (path, set) in &library.atmos {
        for variant in &set.variants {
            out.push((path.as_str(), &variant.path));
        }
    }
    for (path, set) in &library.weapons {
        for record in &set.records {
            for variant in &record.variants {
                out.push((path.as_str(), &variant.path));
            }
        }
    }
    for (path, table) in &library.acknowledgements {
        for set in &table.sets {
            for entry in &set.entries {
                for variant in &entry.variants {
                    out.push((path.as_str(), &variant.path));
                }
            }
        }
    }
    out
}

fn report(name: &str, library: &SoundLibrary) {
    println!("\n{name}:");
    println!("  fx sets           {:>6}", library.fx.len());
    println!("  figure sets       {:>6}", library.figures.len());
    println!("  atmo sets         {:>6}", library.atmos.len());
    println!("  weapon sets       {:>6}", library.weapons.len());
    println!("  acknowledgement   {:>6}", library.acknowledgements.len());
    println!("  trackSkipInPoints {:>6}", library.track_skip.len());
    println!("  config.xml        {:>6}", library.volume.len());
    println!("  cross-fade tables {:>6}", library.crossfade.len());
    println!("  job cross-fades   {:>6}", library.job_crossfade.len());
    println!("  not typed         {:>6}", library.other.len());
    for (path, root) in &library.other {
        println!("      {path} <{root}>");
    }
    println!("  failed            {:>6}", library.failed.len());
    for (path, reason) in &library.failed {
        println!("      {path}: {reason}");
    }
}

#[test]
fn every_gold_sound_document_reads_and_every_path_resolves() {
    let Some(install) = install() else {
        println!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mount = mount(&install);
    let library = SoundLibrary::read(&mount);
    report("Gold", &library);

    // The census of SF2-AUDIO-SETS.
    assert!(library.failed.is_empty(), "{:?}", library.failed);
    assert_eq!(library.fx.len(), FX_SETS);
    assert_eq!(
        library
            .fx
            .keys()
            .filter(|path| path.contains("\\04_spells\\"))
            .count(),
        FX_SETS_IN_SPELLS
    );
    assert_eq!(library.figures.len(), FIGURE_SETS);
    assert_eq!(
        library
            .figures
            .keys()
            .filter(|path| path
                .rsplit('\\')
                .next()
                .is_some_and(|name| name.starts_with("figure_addon1_")))
            .count(),
        FIGURE_SETS_ADDON
    );
    assert_eq!(library.atmos.len(), ATMO_SETS);
    assert_eq!(library.weapons.len(), 1);
    assert_eq!(library.acknowledgements.len(), ACK_FILES);
    assert_eq!(library.track_skip.len(), 1);
    assert_eq!(library.volume.len(), 1);
    assert_eq!(library.crossfade.len(), 1);
    assert_eq!(library.job_crossfade.len(), 1);
    // The speech language file is the one sound tree document this crate does not type.
    assert_eq!(
        library.other,
        vec![(
            "base\\sound\\speech\\language.xml".to_string(),
            "Localization".to_string()
        )]
    );

    // Elements.
    let fx_variants: usize = library.fx.values().map(|set| set.variants.len()).sum();
    assert_eq!(fx_variants, FX_VARIANTS);
    let animations: usize = library
        .figures
        .values()
        .map(|set| set.animations.len())
        .sum();
    let keyframes: usize = library
        .figures
        .values()
        .flat_map(|set| &set.animations)
        .map(|animation| animation.keyframes.len())
        .sum();
    let figure_variants: usize = library
        .figures
        .values()
        .flat_map(|set| &set.animations)
        .flat_map(|animation| &animation.keyframes)
        .map(|keyframe| keyframe.variants.len())
        .sum();
    assert_eq!(animations, FIGURE_ANIMATIONS);
    assert_eq!(keyframes, FIGURE_KEYFRAMES);
    assert_eq!(figure_variants, FIGURE_VARIANTS);
    let atmo_variants: usize = library.atmos.values().map(|set| set.variants.len()).sum();
    assert_eq!(atmo_variants, ATMO_VARIANTS);

    // The weapon table.
    let (weapon_path, weapons) = &library.weapons[0];
    assert_eq!(weapon_path, "base\\sound\\weapons.xml");
    assert_eq!(weapons.volume, Some(1.0));
    assert_eq!(weapons.min_falloff, Some(5.0));
    assert_eq!(weapons.max_falloff, Some(50.0));
    assert_eq!(weapons.records.len(), WEAPON_RECORDS);
    let materials: BTreeSet<&WeaponMaterial> = weapons
        .records
        .iter()
        .map(|record| &record.material)
        .collect();
    assert_eq!(materials.len(), WEAPON_MATERIALS_WRITTEN);
    let weapon_variants: usize = weapons
        .records
        .iter()
        .map(|record| record.variants.len())
        .sum();
    assert_eq!(weapon_variants, WEAPON_VARIANTS);
    // Every record's variant weights add up to 100, the share the engine's pick expects.
    for record in &weapons.records {
        let total: u32 = record
            .variants
            .iter()
            .filter_map(|variant| variant.weight)
            .sum();
        assert_eq!(total, 100, "{} {:?}", record.material.name(), record.action);
        assert!(
            record
                .variants
                .iter()
                .all(|variant| variant.weight.is_some()),
            "{} {:?} has an unweighted variant",
            record.material.name(),
            record.action
        );
    }
    // `kWeaponMaterialTypeSpearClub` is in the executable's 18-name table and has no record.
    assert!(weapons
        .record(&WeaponMaterial::SpearClub, WeaponAction::Hit)
        .is_none());
    assert!(weapons
        .record(&WeaponMaterial::Hand, WeaponAction::Hit)
        .is_some());
    assert!(weapons
        .record(&WeaponMaterial::Hand, WeaponAction::Missed)
        .is_some());

    // The acknowledgement files: base first, add-on second.
    let ack_paths: Vec<&str> = library
        .acknowledgements
        .iter()
        .map(|(path, _)| path.as_str())
        .collect();
    assert_eq!(
        ack_paths,
        vec![
            "base\\sound\\acknowledgement.xml",
            "addon1\\sound\\acknowledgement.xml"
        ]
    );
    for (path, table) in &library.acknowledgements {
        assert!(table.version_ok(), "{path}");
        assert_eq!(table.volume, Some(1.0), "{path}");
        assert_eq!(table.sets.len(), ACK_SETS_PER_FILE, "{path}");
        let variants: usize = table
            .sets
            .iter()
            .flat_map(|set| &set.entries)
            .map(|entry| entry.variants.len())
            .sum();
        assert_eq!(variants, ACK_VARIANTS_PER_FILE, "{path}");
        // Categories 2..4 only (the shipped table has no NPC 1 set).
        let categories: BTreeSet<u32> = table.sets.iter().map(|set| set.category).collect();
        assert_eq!(categories, BTreeSet::from([2, 3, 4]), "{path}");
        // At least one set answers a list of database ids.
        assert!(
            table.sets.iter().any(|set| set.ids.len() > 4),
            "{path} has no multi-id set"
        );
    }

    // The music cross-fade table.
    let (crossfade_path, crossfade) = &library.crossfade[0];
    assert_eq!(crossfade_path, "base\\sound\\crossfadedurationtable.xml");
    assert_eq!(crossfade.default_ms, Some(2000));
    assert_eq!(crossfade.entries.len(), CROSSFADE_CATEGORIES);
    assert_eq!(crossfade.fade_ms(&SoundCategory::None), Some(1000));
    assert_eq!(crossfade.fade_ms(&SoundCategory::Night), Some(5000));
    assert_eq!(crossfade.fade_ms(&SoundCategory::Atmposhere), Some(2500));
    assert_eq!(
        crossfade
            .unknown
            .iter()
            .filter(|note| note.contains("targetTrack="))
            .count(),
        2
    );

    // The animation-job cross-fade table.
    let (job_path, jobs) = &library.job_crossfade[0];
    assert_eq!(job_path, "base\\data\\crossfadedurationtable.xml");
    assert_eq!(jobs.entries.len(), JOB_CROSSFADE_RECORDS);
    assert_eq!(jobs.duration("kVisJobIdle", "kVisJobWalk"), Some(0.1));
    assert_eq!(jobs.duration("kVisJobIdle", "kVisJobTalkListen"), Some(2.0));
    assert_eq!(jobs.duration("kVisJobHit", "kVisJobIdle"), Some(0.1));

    // The track skip points.
    let (skip_path, skip) = &library.track_skip[0];
    assert_eq!(skip_path, "base\\sound\\trackskipinpoints.xml");
    assert_eq!(skip.tracks.len(), SKIP_TRACKS);
    let points: usize = skip.tracks.iter().map(|track| track.points_ms.len()).sum();
    assert_eq!(points, SKIP_POINTS);
    let dragon = skip
        .tracks
        .iter()
        .find(|track| track.file.as_str() == "addon1/sound/00_music/ds_02_land_of_dragons.mp3")
        .expect("ds_02");
    assert_eq!(dragon.points_ms, vec![28720, 126120, 223600]);
    // The shipped file opens its root twice; the reader reports it and still reads every track.
    assert!(skip
        .unknown
        .iter()
        .any(|note| note.contains("trackSkipInPoints")));

    // The volume multipliers.
    let (volume_path, volume) = &library.volume[0];
    assert_eq!(volume_path, "base\\sound\\config.xml");
    assert_eq!(volume.multiplier(VolumeKind::Anim), Some(0.7));
    assert_eq!(volume.multiplier(VolumeKind::Atmosphere), Some(0.8));
    assert_eq!(volume.multiplier(VolumeKind::Effect), Some(0.8));
    assert_eq!(volume.multiplier(VolumeKind::Script), Some(0.8));
    assert_eq!(volume.multiplier(VolumeKind::Ui), Some(0.6));
    assert_eq!(volume.multiplier(VolumeKind::Weapon), Some(0.8));
    assert_eq!(volume.multiplier(VolumeKind::Staff), None);
    assert_eq!(volume.multiplier(VolumeKind::Speech), None);

    // Every variant path resolves through the mount, except the measured dangling records.
    let variants = all_variants(&library);
    assert_eq!(variants.len(), ALL_VARIANTS);
    let mut dangling: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut distinct: BTreeSet<&str> = BTreeSet::new();
    let mut records = 0usize;
    for (document, path) in &variants {
        assert!(
            path.is_audio(),
            "{document}: {} is not audio",
            path.as_str()
        );
        assert!(
            !path.as_str().contains(".."),
            "{document}: {} leaves the install",
            path.as_str()
        );
        if path.resolve(&mount).is_none() {
            records += 1;
            distinct.insert(path.as_str());
            dangling.entry(document).or_default().insert(path.as_str());
        }
    }
    assert_eq!(records, DANGLING_RECORDS, "{dangling:#?}");
    assert_eq!(distinct.len(), DANGLING_PATHS, "{dangling:#?}");
    println!(
        "\n  dangling variant records {records}, distinct paths {}, documents {}:",
        distinct.len(),
        dangling.len()
    );
    for (document, paths) in &dangling {
        // Every dangling path belongs to an add-on figure set.
        assert!(
            document.contains("figure_addon1_"),
            "{document} names {paths:?}"
        );
        for path in paths {
            assert!(
                path.starts_with("base/sound/09_combat_a1/")
                    || path.starts_with("base/sound/02_units_a1/"),
                "{document} names {path}"
            );
        }
        println!("      {document}: {} paths", paths.len());
    }

    // Spot checks of the parsed content (SF2-AUDIO-SETS-CHAR, -ATMO).
    let worker = library
        .figure("base/sound/figure_human_worker.xml")
        .expect("figure_human_worker");
    assert_eq!(worker.version, Some(2));
    assert_eq!(worker.animations.len(), 12);
    let walk = worker
        .animation_ending("figure_human_worker_walk.ska")
        .expect("walk");
    assert_eq!(walk.min_falloff, 2.0);
    assert_eq!(walk.max_falloff, 47.0);
    assert_eq!(walk.volume, 0.57);
    assert_eq!(walk.pitch, 1.0);
    assert_eq!(walk.keyframes.len(), 2);
    assert_eq!(walk.keyframes[0].time, 0.245);
    assert_eq!(walk.keyframes[1].time, 0.747);
    assert_eq!(walk.keyframes[0].variants.len(), 6);
    assert_eq!(
        walk.keyframes[0]
            .variants
            .iter()
            .map(|variant| variant.weight)
            .collect::<Vec<_>>(),
        vec![Some(20), Some(16), Some(16), Some(16), Some(16), Some(16)]
    );

    let forest = library
        .atmos
        .get("base\\sound\\00_atmoset_forest_day.xml")
        .expect("forest day");
    assert_eq!(forest.volume, 0.8);
    assert_eq!(forest.stereo_volume, 0.35);
    assert_eq!(
        forest.stereo.as_ref().map(SoundPath::as_str),
        Some("./addon1/sound/01_ambient/amb_atmo_forest.wav")
    );
    assert_eq!(forest.variants.len(), 23);
    let bird = &forest.variants[0];
    assert!((bird.volume - 0.7 * 0.8).abs() < 1e-6, "{}", bird.volume);
    assert_eq!(bird.weight, 3);
    assert_eq!(bird.falloff_min, 7.0);
    assert_eq!(bird.falloff_max, 77.0);
}

#[test]
fn the_other_installs_are_reported() {
    for (name, install) in [
        ("Faith in Destiny", fid_install()),
        ("Demons of the Past", dotp_install()),
    ] {
        let Some(install) = install else {
            println!("skipped: {name} is not installed");
            continue;
        };
        let mount = mount(&install);
        let library = SoundLibrary::read(&mount);
        report(name, &library);
        assert!(library.failed.is_empty(), "{:?}", library.failed);
        // Every install ships at least the add-on figure sets it needs.
        assert!(!library.figures.is_empty(), "{name}");
    }
}

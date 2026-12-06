// SPDX-License-Identifier: GPL-3.0-or-later
//! Speech, over the real installs: the tag's file, the decoded length, the one-voice queue and
//! the mixer path.
//!
//! Each product is skipped when `SPELLFORCE2_INSTALL` / `SPELLFORCE2_FID_INSTALL` /
//! `SPELLFORCE2_DOTP_INSTALL` is absent. The counts are the measurements of
//! `docs/spec/SF2-AUDIO.md` (SF2-AUDIO-SPEECH-*):
//!
//! * Gold ships **354 distinct `p301_*.mp3` stems** (424 mount keys: 284 distinct plain stems,
//!   70 in `speech/male/` and 70 in `speech/female/`; the 70 PC stems sit in both sex folders,
//!   and two plain stems override an earlier pak record, hence 426 records and 354 names);
//! * P302 ships 204 and P401 108 distinct stems (P401 lives under `addon1`);
//! * of the 20 golden P301 dialog tags of `SF2-TEXT-CENSUS`, **18 have a voice**; the two
//!   `P301_DLG_FORRESTSHRINE_*` lines ship no file;
//! * two P301 stems ship no `.ska` and still resolve;
//! * Faith in Destiny and Demons of the Past ship `language.xml` `german` and their own
//!   add-on voice sets (`addon2`/`addon3`), which the product layer order finds.
//!
//! Run with `cargo test -p sf2-audio --test all -- --nocapture` to see the report.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeSet;

use sf2_audio::speech::{
    latch_ticks, no_clip_ticks, render_line, Latch, Sex, SpeechResolver, SpeechScheduler,
    LINE_TAIL_SECONDS, NO_CLIP_SECONDS,
};
use sf2_pak::{Installs, Product, ProductMount};
use sf_audio::{CueKind, MemorySink, OutputFormat};
use sf_core::error::R;
use sf_sound::{Bus, CueLoader, SoundConfig, SoundSystem, StreamLibrary};

/// The 20 P301 dialog tags of `SF2-TEXT-CENSUS`, exactly as Gold's `base/data/english.cff`
/// spells them (`crates/sf2-data/tests/text.rs::P301_GOLDEN`).
const P301_GOLDEN: [&str; 20] = [
    "P301_DLG_EINAR_001PC",
    "P301_DLG_EINAR_002",
    "P301_DLG_EINAR_003PC",
    "P301_DLG_EINAR_004",
    "P301_DLG_EINAR_005",
    "P301_DLG_EINAR_006",
    "P301_DLG_EINAR_007",
    "P301_DLG_EINAR_008PC",
    "P301_DLG_EINAR_009",
    "P301_DLG_FALKMAR_001",
    "P301_DLG_FALKMAR_002PC",
    "P301_DLG_FALKMAR_003",
    "P301_DLG_FALKMAR_004",
    "P301_DLG_FORRESTSHRINE_001PC",
    "P301_DLG_FORRESTSHRINE_002",
    "P301_DLG_IO_001",
    "P301_DLG_IO_002PC",
    "P301_DLG_IO_003",
    "P301_DLG_IO_004PC",
    "P301_DLG_IO_005",
];

const BASE_SPEECH: &str = "base\\sound\\speech\\";
const ADDON1_SPEECH: &str = "addon1\\sound\\speech\\";

fn open(product: Product) -> Option<ProductMount> {
    let installs = Installs::from_env();
    if installs.root(product).is_none() {
        eprintln!("skipped: {} is not installed", product.name());
        return None;
    }
    Some(installs.open(product).unwrap())
}

/// A map's shipped voice files split by folder: plain, `male/`, `female/`, each a set of stems,
/// plus the count of files (a stem may ship twice in one folder across paks).
fn stems(
    mount: &ProductMount,
    roots: &[&str],
    map: &str,
) -> (BTreeSet<String>, BTreeSet<String>, BTreeSet<String>, usize) {
    let mut plain = BTreeSet::new();
    let mut male = BTreeSet::new();
    let mut female = BTreeSet::new();
    let mut files = 0;
    for key in mount.mount().keys() {
        if !key.ends_with(".mp3") {
            continue;
        }
        let Some(rest) = roots.iter().find_map(|root| key.strip_prefix(*root)) else {
            continue;
        };
        let Some(name) = rest
            .rsplit('\\')
            .next()
            .and_then(|name| name.strip_suffix(".mp3"))
        else {
            continue;
        };
        if !name.starts_with(map) {
            continue;
        }
        files += 1;
        match rest.split('\\').collect::<Vec<_>>().as_slice() {
            [.., sex, _] if *sex == "male" => {
                male.insert(name.to_string());
            }
            [.., sex, _] if *sex == "female" => {
                female.insert(name.to_string());
            }
            _ => {
                plain.insert(name.to_string());
            }
        }
    }
    (plain, male, female, files)
}

/// The sex the resolver needs for a stem: none in the plain folder, else the folder it ships in.
/// The engine takes it from the speaker (`SF2-AUDIO-SPEECH-PATH`); the corpus only asks that some
/// speaker resolves.
fn sex_for(plain: &BTreeSet<String>, male: &BTreeSet<String>, stem: &str) -> Option<Sex> {
    if plain.contains(stem) {
        None
    } else if male.contains(stem) {
        Some(Sex::Male)
    } else {
        Some(Sex::Female)
    }
}

/// Every distinct `p301_*.mp3` stem Gold ships resolves through the tag rule (SF2-AUDIO-SPEECH-PATH).
#[test]
fn every_p301_voice_stem_resolves() {
    let Some(mount) = open(Product::Gold) else {
        return;
    };
    let (plain, male, female, files) = stems(&mount, &[BASE_SPEECH], "p301_");
    assert_eq!(
        (plain.len(), male.len(), female.len(), files),
        (284, 70, 70, 424),
        "Gold's p301 keys: 284 distinct plain, 70 male, 70 female (426 pak records: 2 overridden)"
    );
    assert_eq!(male, female, "every PC stem ships in both sex folders");
    let all: BTreeSet<&String> = plain.iter().chain(male.iter()).collect();
    assert_eq!(all.len(), 354, "the distinct p301 stems");

    let resolver = SpeechResolver::for_product(&mount);
    let mut unresolved = Vec::new();
    for stem in &all {
        let sex = sex_for(&plain, &male, stem);
        match resolver.resolve_key(stem, sex) {
            Some(key) => assert!(
                key.ends_with(&format!("\\{stem}.mp3")) || key.ends_with(&format!("{stem}.mp3")),
                "{stem} resolved to {key}"
            ),
            None => unresolved.push((*stem).clone()),
        }
    }
    assert!(
        unresolved.is_empty(),
        "{} of 354 p301 stems did not resolve: {unresolved:?}",
        unresolved.len()
    );
    eprintln!("p301: 354 distinct stems (424 keys), all resolved");
}

/// P302's and P401's stems resolve too; P401's lines live under `addon1` (SF2-AUDIO-SPEECH-PATH).
#[test]
fn every_p302_and_p401_voice_stem_resolves() {
    let Some(mount) = open(Product::Gold) else {
        return;
    };
    let resolver = SpeechResolver::for_product(&mount);
    for (map, expected) in [("p302_", 204usize), ("p401_", 108usize)] {
        let (plain, male, female, _) = stems(&mount, &[BASE_SPEECH, ADDON1_SPEECH], map);
        let all: BTreeSet<&String> = plain
            .iter()
            .chain(male.iter())
            .chain(female.iter())
            .collect();
        assert_eq!(all.len(), expected, "{map} stems");
        let mut unresolved = Vec::new();
        for stem in &all {
            if resolver
                .resolve_key(stem, sex_for(&plain, &male, stem))
                .is_none()
            {
                unresolved.push((*stem).clone());
            }
        }
        assert!(unresolved.is_empty(), "{map}: unresolved {unresolved:?}");
        eprintln!("{map}: {} distinct stems, all resolved", all.len());
    }
}

/// The 20 golden P301 dialog tags: 18 have a voice, the two `FORRESTSHRINE` lines do not
/// (SF2-AUDIO-SPEECH-PATH; the measured absence is the answer, not a failure).
#[test]
fn twenty_p301_dialog_tags_resolve_where_they_have_a_voice() {
    let Some(mount) = open(Product::Gold) else {
        return;
    };
    let resolver = SpeechResolver::for_product(&mount);
    let mut resolved = Vec::new();
    let mut missing = Vec::new();
    for tag in P301_GOLDEN {
        // The PC tags live in `male/` and `female/` both; the avatar's sex picks the bank.
        let sex = if tag.ends_with("PC") {
            Some(Sex::Female)
        } else {
            None
        };
        match resolver.resolve_key(tag, sex) {
            Some(key) => resolved.push(key),
            None => missing.push(tag),
        }
    }
    assert_eq!(resolved.len(), 18, "18 of the 20 golden tags have a voice");
    assert_eq!(
        missing,
        ["P301_DLG_FORRESTSHRINE_001PC", "P301_DLG_FORRESTSHRINE_002"],
        "the two shrine lines ship no voice file"
    );
    // A PC tag's file is the sex folder's, not the plain folder's.
    assert!(
        resolved
            .iter()
            .any(|key| key.starts_with("base\\sound\\speech\\female\\p301_dlg_einar_001pc")),
        "{resolved:?}"
    );
    assert!(
        resolver
            .resolve_key("P301_DLG_EINAR_001PC", Some(Sex::Male))
            .is_some_and(|key| key.starts_with("base\\sound\\speech\\male\\")),
        "the male bank holds the same line"
    );
    assert!(
        resolver.resolve_key("P301_DLG_EINAR_001PC", None).is_none(),
        "a PC line is not in the plain folder"
    );
    eprintln!("golden tags: 18 resolved, 2 without a voice: {missing:?}");
}

/// A stem without a `.ska` still resolves, and the companion is optional (SF2-AUDIO-SPEECH-SKA).
#[test]
fn a_stem_without_a_ska_resolves() {
    let Some(mount) = open(Product::Gold) else {
        return;
    };
    let resolver = SpeechResolver::for_product(&mount);
    for stem in [
        "p301_tut_tutorial_t322_tutorialspeaker",
        "p301_tut_tutorial_t323_tutorialspeaker",
    ] {
        assert!(
            resolver.companion_key(stem, None).is_none(),
            "{stem} ships no .ska"
        );
        let line = resolver.line(stem, None).expect("the voice file resolves");
        assert!(line.seconds() > 0.0, "{stem}: the clip decodes");
        assert!(line.companion().is_none());
    }
    // A normal line has one beside it, with the same stem.
    let line = resolver
        .line("P301_DLG_EINAR_001PC", Some(Sex::Male))
        .expect("a voiced line");
    assert_eq!(
        line.companion(),
        Some("base\\sound\\speech\\male\\p301_dlg_einar_001pc.ska")
    );
}

/// A `MemorySink` run plays one line whose rendered length is the decoded MP3's (±1 frame)
/// (SF2-AUDIO-SPEECH-PLAY).
#[test]
fn a_line_renders_its_decoded_length() {
    let Some(mount) = open(Product::Gold) else {
        return;
    };
    let resolver = SpeechResolver::for_product(&mount);
    let line = resolver
        .line("P301_DLG_EINAR_002", None)
        .expect("the line resolves");
    let format = OutputFormat::of(line.audio()).expect("the clip's own format");
    let mut sink = MemorySink::with_format(format);
    let report = render_line(&mut sink, &line).expect("the line renders");
    assert_eq!(report.format, format);
    assert!(report.render.is_exact());
    let decoded = line.audio().frames;
    let difference = report.accepted as i128 - decoded as i128;
    assert!(
        difference.abs() <= 1,
        "rendered {} frames, decoded {decoded}",
        report.accepted
    );
    assert_eq!(
        u64::try_from(report.accepted).unwrap_or(u64::MAX),
        sink.frames()
    );
    assert!(sink.finished());
    eprintln!(
        "line {:?}: {} frames at {} Hz = {:.3} s, latch {} ticks",
        line.path(),
        decoded,
        line.audio().sample_rate,
        line.seconds(),
        line.ticks()
    );
}

/// The length rule is the script host's own: the same tag, the same file, the same latch
/// (`SF2-SCRIPT-CMD-CUTSCENESAYTIME`, `SF2-AUDIO-SPEECH-PLAY`).
#[test]
fn the_length_rule_matches_the_script_hosts_speech_timing() {
    let Some(mount) = open(Product::Gold) else {
        return;
    };
    let resolver = SpeechResolver::for_product(&mount);
    for (tag, sex) in [
        ("P301_DLG_EINAR_001PC", Some(Sex::Male)),
        ("P301_DLG_EINAR_002", None),
        ("P301_DLG_IO_003", None),
    ] {
        let line = resolver.line(tag, sex).expect("the line resolves");
        let bytes = mount.mount().read(line.path()).expect("the resolved bytes");
        let script_seconds =
            sf2_script::speech::mp3_seconds(&bytes).expect("the script host reads it");
        // The script host counts the whole file, the ID3v2 tag included; the decoder starts at
        // the first frame, so the estimate is a little longer (about 0.06 s at 128 kbit/s).
        let difference = (script_seconds - line.seconds()).abs();
        assert!(
            difference < 0.2,
            "{tag}: script {script_seconds} s, decoded {} s",
            line.seconds()
        );
        let script_ticks = latch_ticks(script_seconds);
        let decoded_ticks = line.ticks();
        assert!(
            script_ticks.abs_diff(decoded_ticks) <= 1,
            "{tag}: script latch {script_ticks}, decoded {decoded_ticks}"
        );
        // The path rule is the script host's too, for the engine's two roots.
        let mut expected = sf2_script::speech::speech_paths(
            tag.to_ascii_lowercase().as_str(),
            sex.map(Sex::folder),
        );
        expected
            .iter_mut()
            .for_each(|path| *path = path.to_ascii_lowercase().replace('/', "\\"));
        assert_eq!(resolver.candidates(tag, sex), expected);
    }
    // Without a readable clip the script host takes the engine's 5.0 s, the latch adds the tail.
    assert!((sf2_script::speech::NO_CLIP_SECONDS - NO_CLIP_SECONDS).abs() < f32::EPSILON);
    assert!((sf2_script::speech::LINE_TAIL_SECONDS - LINE_TAIL_SECONDS).abs() < f32::EPSILON);
    assert_eq!(no_clip_ticks(), 55);
}

/// The one-voice queue is driven by ticks and independent of any clock (SF2-AUDIO-SPEECH-ONE-VOICE).
#[test]
fn the_one_voice_queue_takes_a_line_at_a_time() {
    let Some(mount) = open(Product::Gold) else {
        return;
    };
    let resolver = SpeechResolver::for_product(&mount);
    let first = resolver
        .line("P301_DLG_EINAR_002", None)
        .expect("first line")
        .latch();
    let second = resolver
        .line("P301_DLG_EINAR_004", None)
        .expect("second line")
        .latch();
    let mut scheduler = SpeechScheduler::new();
    assert!(scheduler.request(first.clone(), 0), "the first line starts");
    assert!(
        !scheduler.request(second.clone(), 3),
        "a line during the first waits"
    );
    assert_eq!(scheduler.waiting(), 1);
    assert_eq!(
        scheduler.playing().map(|latch| latch.tag.as_str()),
        Some(first.tag.as_str())
    );
    let started = scheduler
        .advance(u64::from(first.ticks))
        .expect("the second line starts when the first latch ends");
    assert_eq!(started, second);
    assert_eq!(scheduler.waiting(), 0);
    assert_eq!(
        scheduler.advance(u64::from(first.ticks + second.ticks) + 1),
        None
    );
}

#[test]
fn every_line_of_a_sequence_keeps_its_own_latch() {
    // Two synthetic lines: 10 ticks = 1.0 s and 20 ticks = 2.0 s, plus the 0.5 s tail each.
    let mut scheduler = SpeechScheduler::new();
    assert!(scheduler.request(
        Latch {
            tag: "a".to_string(),
            path: "x".to_string(),
            ticks: 10,
        },
        0
    ));
    assert!(!scheduler.request(
        Latch {
            tag: "b".to_string(),
            path: "y".to_string(),
            ticks: 20,
        },
        1
    ));
    assert_eq!(scheduler.remaining(4), 6);
    let next = scheduler.advance(10).expect("b starts at tick 10");
    assert_eq!(next.ticks, 20);
    assert_eq!(scheduler.remaining(10), 20);
    assert_eq!(scheduler.advance(29), None);
    assert!(!scheduler.is_speaking(30));
}

/// The decoded line plays through `SoundSystem::play_clip` on the speech bus
/// (SF2-AUDIO-SPEECH-PLAY).
#[test]
fn a_line_plays_on_the_speech_bus_through_play_clip() {
    struct NoCues;
    impl CueLoader for NoCues {
        fn load(&mut self, kind: CueKind, name: &str) -> R<sf_audio::DecodedAudio> {
            Err(sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                .context(format!("no cue {kind:?} {name}; this test plays a clip")))
        }
    }

    let Some(mount) = open(Product::Gold) else {
        return;
    };
    let resolver = SpeechResolver::for_product(&mount);
    let line = resolver
        .line("P301_DLG_EINAR_002", None)
        .expect("the line resolves");
    let mut system = SoundSystem::offline(
        SoundConfig::default(),
        Box::new(NoCues),
        StreamLibrary::default(),
    )
    .expect("the offline mixer");
    let id = system
        .play_clip(line.play_request().expect("the request"))
        .expect("the line plays");
    assert_eq!(system.voice_bus(id), Some(Bus::Speech));
    assert!(system.is_playing(id));

    // Render 10 ms blocks until the voice ends; the mixer resamples to its own rate.
    let mixer_rate = u64::from(SoundConfig::default().sample_rate);
    let clip_rate = u64::from(line.audio().sample_rate.max(1));
    let expected = line.audio().frames * mixer_rate / clip_rate;
    let mut block = vec![0.0f32; 2 * (mixer_rate as usize / 100)];
    let step = mixer_rate / 100;
    let mut rendered = 0u64;
    while system.is_playing(id) && rendered < expected * 2 + mixer_rate {
        system.render(&mut block);
        rendered += step;
    }
    assert!(!system.is_playing(id), "the voice ends on its own");
    let difference = rendered.abs_diff(expected);
    assert!(
        difference <= mixer_rate / 50,
        "rendered {rendered} frames at {mixer_rate} Hz, expected about {expected}"
    );
    eprintln!("play_clip: {rendered} frames at {mixer_rate} Hz (clip {expected})");
}

/// The first quoted string at or after `from`, and the index just past its closing quote.
fn quoted_after(text: &str, from: usize) -> Option<(String, usize)> {
    let open = text.get(from..)?.find('"')? + from;
    let rest = text.get(open + 1..)?;
    let close = rest.find('"')?;
    Some((rest.get(..close)?.to_string(), open + 1 + close + 1))
}

/// Every distinct tag the `CScriptActionSay` calls of a map's Lua scripts pass, read through the
/// mount (the tag-to-file link's real input, `SF2-AUDIO-SPEECH-PATH`).
fn say_tags(mount: &ProductMount, map: &str) -> BTreeSet<String> {
    let mut tags = BTreeSet::new();
    for key in mount.mount().keys() {
        if !key.ends_with(".lua") {
            continue;
        }
        let wanted = ["campaign", "coop"]
            .iter()
            .any(|kind| key.contains(&format!("\\map\\{kind}\\{map}")));
        if !wanted {
            continue;
        }
        let Ok(bytes) = mount.read(key) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        for line in text.lines() {
            let mut at = 0;
            while let Some(found) = line
                .get(at..)
                .and_then(|rest| rest.find("CScriptActionSay"))
            {
                let call = at + found + "CScriptActionSay".len();
                let Some((_, after_speaker)) = quoted_after(line, call) else {
                    break;
                };
                let Some((tag, next)) = quoted_after(line, after_speaker) else {
                    break;
                };
                if !tag.is_empty() {
                    tags.insert(tag);
                }
                at = next;
            }
        }
    }
    tags
}

/// Twenty `Say` tags of each Gold campaign map resolve (and the measured totals do):
/// P301 55 of 62, P302 135 of 157, P401 33 of 37 have a voice (SF2-AUDIO-SPEECH-PATH).
#[test]
fn twenty_say_tags_of_each_campaign_resolve() {
    let Some(mount) = open(Product::Gold) else {
        return;
    };
    let resolver = SpeechResolver::for_product(&mount);
    let voiced = |tag: &str| {
        // A PC tag lives in the male and the female folder; the other lines in the plain one.
        resolver
            .resolve_key(tag, Some(Sex::Male))
            .or_else(|| resolver.resolve_key(tag, Some(Sex::Female)))
            .or_else(|| resolver.resolve_key(tag, None))
            .is_some()
    };
    for (map, all, with_voice) in [("p301", 62, 55), ("p302", 157, 135), ("p401", 37, 33)] {
        let tags = say_tags(&mount, map);
        assert_eq!(tags.len(), all, "{map}: Say tags in the map's scripts");
        let voiced: Vec<&String> = tags.iter().filter(|tag| voiced(tag)).collect();
        assert_eq!(voiced.len(), with_voice, "{map}: tags with a voice file");
        assert!(voiced.len() >= 20, "{map}: twenty tags to resolve");
        for tag in voiced.iter().take(20) {
            let sex = if resolver.resolve_key(tag, Some(Sex::Male)).is_some() {
                Some(Sex::Male)
            } else if resolver.resolve_key(tag, Some(Sex::Female)).is_some() {
                Some(Sex::Female)
            } else {
                None
            };
            let key = resolver
                .resolve_key(tag, sex)
                .unwrap_or_else(|| panic!("{map}: {tag} resolves"));
            assert!(
                key.ends_with(&format!("{}.mp3", tag.to_ascii_lowercase())),
                "{map}: {tag} -> {key}, the tag lower-cased"
            );
            let line = resolver
                .line(tag, sex)
                .unwrap_or_else(|error| panic!("{map}: {tag}: {error}"));
            assert!(line.seconds() > 0.0, "{map}: {tag} decodes");
        }
        eprintln!(
            "{map}: {} Say tags, {} with a voice, the first 20 resolve",
            all, with_voice
        );
    }
}

/// The add-ons speak German and their own voice sets live one layer up, which the product's slot
/// order finds (SF2-AUDIO-SPEECH-LANGUAGE).
#[test]
fn the_addons_resolve_their_own_german_voices() {
    for (product, tag) in [
        (Product::FaithInDestiny, "P500_CRY_BUILD_T001_AVATAR"),
        (Product::DemonsOfThePast, "P701_CRY_ATTACKWAVE_T001_AVATAR"),
    ] {
        let Some(mount) = open(product) else {
            continue;
        };
        let resolver = SpeechResolver::for_product(&mount);
        assert_eq!(
            resolver.installed().as_str(),
            "german",
            "{} ships language.xml german",
            product.name()
        );
        assert_eq!(resolver.language(), resolver.installed());
        let line = resolver
            .line(tag, Some(Sex::Male))
            .unwrap_or_else(|error| panic!("{tag} on {}: {error}", product.name()));
        assert!(line.seconds() > 0.0);
        eprintln!(
            "{}: {tag} -> {} ({:.2} s)",
            product.name(),
            line.path(),
            line.seconds()
        );
    }
}

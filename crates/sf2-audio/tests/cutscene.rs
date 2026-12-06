// SPDX-License-Identifier: GPL-3.0-or-later
//! Cutscene voice lines over the shipped data: the map's `dialog\cutscenetext.lua` entry, the take
//! name it yields, and the voice file and 9050 text record that name is the key of
//! (`SF2-AUDIO-SPEECH-CUTSCENE`).
//!
//! Measured on Gold (which also carries the add-on's `addon1` layer):
//!
//! * P301 `p301_iron_fields` lists **118** cutscene takes; all **118** have a voice file - 114
//!   built `P301_CUT_*` names and the four `07Thoratalk` lines whose entry carries its own `Tag`
//!   (`P301_DLG_THORA_001..004PC`), whose voices are the `p301_dlg_thora_*` files;
//! * every one of the 118 take names in upper case is a **9050** record (the line's text);
//! * P401 `winterlight_peak` lists **38** takes, **32** of them voiced under `addon1`, and all 38
//!   have a text record.
//!
//! Run with `cargo test -p sf2-audio --test all -- --nocapture` to see the report. Skips when the
//! install is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf2_audio::cutscene::{text_key, voice_stem, CutsceneText};
use sf2_audio::speech::{Sex, SpeechResolver};
use sf2_data::text::language::TextLanguage;
use sf2_data::text::Texts;
use sf2_pak::{Installs, Product, ProductMount};

fn open(product: Product) -> Option<ProductMount> {
    let installs = Installs::from_env();
    if installs.root(product).is_none() {
        eprintln!("skipped: {} is not installed", product.name());
        return None;
    }
    Some(installs.open(product).unwrap())
}

/// The voice key a take's stem resolves to: the plain folder first, then the two sex folders (the
/// world keeps no speaker sex; `SF2-AUDIO-SPEECH-SEX`).
fn resolve(resolver: &SpeechResolver<'_>, stem: &str) -> Option<String> {
    for sex in [None, Some(Sex::Male), Some(Sex::Female)] {
        if let Some(key) = resolver.resolve_key(stem, sex) {
            return Some(key);
        }
    }
    None
}

fn count(
    mount: &ProductMount,
    texts: &Texts,
    map: &str,
) -> (usize, usize, Vec<String>, Vec<String>) {
    let file = CutsceneText::read(mount.mount(), map).expect("the map's cutscenetext.lua");
    let resolver = SpeechResolver::for_product(mount);
    let mut voiced = 0usize;
    let mut unvoiced = Vec::new();
    let mut without_text = Vec::new();
    for (tag, line) in file.entries() {
        let stem = voice_stem(map, line).expect("a take name");
        let key = text_key(map, line).expect("a 9050 key");
        match resolve(&resolver, &stem) {
            Some(found) => {
                voiced += 1;
                assert!(
                    found.ends_with(&format!("{stem}.mp3")),
                    "{tag}: {stem} resolved to {found}"
                );
            }
            None => unvoiced.push(stem.clone()),
        }
        if !texts.has_dialog(&key) {
            without_text.push(format!("{tag} -> {key}"));
        }
    }
    (file.len(), voiced, unvoiced, without_text)
}

/// Every P301 cutscene take names its voice, and the take name in upper case is its 9050 text.
#[test]
fn every_p301_cutscene_take_names_its_voice_and_its_text_record() {
    let Some(mount) = open(Product::Gold) else {
        return;
    };
    let texts = Texts::from_mount(&mount, TextLanguage::default()).expect("Gold's English");
    let map = "base\\map\\campaign\\p301_iron_fields.map";
    let (entries, voiced, unvoiced, without_text) = count(&mount, &texts, map);
    assert_eq!(entries, 118, "P301's cutscene takes");
    assert_eq!(voiced, 118, "P301's voiced cutscene takes");
    assert_eq!(unvoiced, Vec::<String>::new());
    assert_eq!(
        without_text,
        Vec::<String>::new(),
        "every take has a 9050 text record"
    );

    // The four entries that carry their own Tag go to the dialog line they name.
    let file = CutsceneText::read(mount.mount(), map).expect("P301's cutscenetext.lua");
    let thoratalk = [
        ("CS7Thora01", "p301_dlg_thora_001"),
        ("CS7Thora02", "p301_dlg_thora_002pc"),
        ("CS7Thora03", "p301_dlg_thora_003"),
        ("CS7Thora04", "p301_dlg_thora_004"),
    ];
    let resolver = SpeechResolver::for_product(&mount);
    for (tag, stem) in thoratalk {
        let line = file.entry(tag).expect("the Thora take");
        assert_eq!(voice_stem(map, line).as_deref(), Some(stem));
        assert_eq!(text_key(map, line), Some(stem.to_ascii_uppercase()));
        assert!(resolve(&resolver, stem).is_some(), "{stem}");
        assert!(texts.has_dialog(&stem.to_ascii_uppercase()));
    }

    // The opening cutscene's seven lines, in order, and the record each one's text comes from.
    let opening = [
        ("Bor0", "p301_cut_01intro_t001_bor"),
        ("Avatar1", "p301_cut_01intro_t002_avatar"),
        ("Bor1", "p301_cut_01intro_t003_bor"),
        ("Avatar2", "p301_cut_01intro_t004_avatar"),
        ("Bor2", "p301_cut_01intro_t005_bor"),
        ("Bor3", "p301_cut_01intro_t006_bor"),
        ("Bor4", "p301_cut_01intro_t007_bor"),
    ];
    for (tag, stem) in opening {
        let line = file.entry(tag).expect("the opening's take");
        assert_eq!(voice_stem(map, line).as_deref(), Some(stem));
        assert!(resolve(&resolver, stem).is_some(), "{stem}");
        let key = text_key(map, line).expect("a 9050 key");
        assert_eq!(key, stem.to_ascii_uppercase());
    }
    let bor0 = file.entry("Bor0").expect("Bor0");
    let key = text_key(map, bor0).expect("a 9050 key");
    assert_eq!(key, "P301_CUT_01INTRO_T001_BOR");
    assert!(
        texts
            .dialog(&key)
            .is_some_and(|text| text.contains("knew you'd come here first")),
        "the English record of the opening line: {:?}",
        texts.dialog(&key)
    );
    eprintln!(
        "p301: {entries} takes, {voiced} voiced, {} unvoiced",
        unvoiced.len()
    );
}

/// The add-on's P401 map names its takes under `addon1` (`SF2-AUDIO-SPEECH-LAYERS`).
#[test]
fn the_addons_p401_cutscene_takes_name_their_voices() {
    let Some(mount) = open(Product::Gold) else {
        return;
    };
    let texts = Texts::from_mount(&mount, TextLanguage::default()).expect("Gold's English");
    let map = "addon1\\map\\campaign\\p401_winterlight_peak.map";
    let (entries, voiced, unvoiced, without_text) = count(&mount, &texts, map);
    assert_eq!(entries, 38, "P401's cutscene takes");
    assert_eq!(voiced, 32, "P401's voiced takes under addon1");
    assert!(
        without_text.is_empty(),
        "P401's takes have their text records: {without_text:?}"
    );
    eprintln!(
        "p401: {entries} takes, {voiced} voiced, {} unvoiced",
        unvoiced.len()
    );
}

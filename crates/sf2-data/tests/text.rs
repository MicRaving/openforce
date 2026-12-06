// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus test: the language files of the three installs (`docs/spec/SF2-TEXT.md`).
//!
//! The numbers are the SF2-TEXT-CENSUS counts and the probes of lane `sf2textR`
//! (`target\sf2-effort\sf2textR\REPORT.md`, `out\lang_shapes.txt`, `out\collide.txt`,
//! `out\markup.txt`, `out\quest_join.txt`, `out\names.txt`, `out\p301_tags_probe.txt`). Each product
//! is skipped when its install is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeSet;

use sf2_data::layers::LayerStack;
use sf2_data::tables::UnitShare;
use sf2_data::text::{
    self, Line, Span, TextLanguage, TextTable, Texts, DIALOG_CHUNK, TEXT_CHUNKS, UI_CHUNK,
};
use sf2_data::Database;
use sf2_pak::{Installs, Layer, Product, ProductMount};

/// The 20 P301 dialog lines of the lane report, exactly as Gold `base/data/english.cff` spells them.
const P301_GOLDEN: [(&str, &str); 20] = [
    ("P301_DLG_EINAR_001PC", "<no>I am sorry, Einar."),
    (
        "P301_DLG_EINAR_002",
        "<no>I <eangry>don't understand anything any<taunt>more! What's gotten into you?",
    ),
    (
        "P301_DLG_EINAR_003PC",
        "There is a second soul in my blood. It's the oath of the Shaikan.",
    ),
    (
        "P301_DLG_EINAR_004",
        "So that explains the reputation of <point>the dragonblooded people! Why didn't you warn us?",
    ),
    (
        "P301_DLG_EINAR_005",
        "<no>From now on I <erelease>cannot assist you anymore! But if ever you come to Nortander, I will help the best I can!",
    ),
    (
        "P301_DLG_EINAR_006",
        "I will give you our emblem, the Plate Armor of Utran.",
    ),
    (
        "P301_DLG_EINAR_007",
        "<point>Carry it proudly and you will always find friends in the House of Utran!",
    ),
    ("P301_DLG_EINAR_008PC", "<military>Farewell, Einar."),
    (
        "P301_DLG_EINAR_009",
        "<military>Good luck! And... stick with your own soul.",
    ),
    (
        "P301_DLG_FALKMAR_001",
        "The Pact is expecting <taunt>us! We're caught in a trap!",
    ),
    (
        "P301_DLG_FALKMAR_002PC",
        "The frontier is closed by a magic barrier! And between us and that coastal pathway, there is <no>at least one strong camp of the Pact!",
    ),
    (
        "P301_DLG_FALKMAR_003",
        "High up in the North there is an <point>outpost of the Iron Falcons! <yes>You have to combine their forces with yours!",
    ),
    (
        "P301_DLG_FALKMAR_004",
        "<point>The Pact won't expect that! Send griffon riders over the wall<taunt> and let them contact the Paladins of the outpost!",
    ),
    (
        "P301_DLG_FORRESTSHRINE_001PC",
        "(Sacrifice 1000 Lenya to call the Treants.)",
    ),
    (
        "P301_DLG_FORRESTSHRINE_002",
        "(From the woods you can hear murmuring and creaking getting louder and louder.)",
    ),
    (
        "P301_DLG_IO_001",
        "<eangry>Don't you have any tactics against those invisible creatures?",
    ),
    (
        "P301_DLG_IO_002PC",
        "<no><esad>No! Even the Order doesn't know any way to <erelease>make them visible!",
    ),
    (
        "P301_DLG_IO_003",
        "Ah, what has become of your wisdom, you humans.... <erelease>All right, <point>listen! There is this large old forest to the West, right?",
    ),
    ("P301_DLG_IO_004PC", "<ehigh>Grimroot, <yes>yes!"),
    (
        "P301_DLG_IO_005",
        "It must be a very old forest, as I can feel many Treants there! But they are asleep! <point><ehigh>Is there a shrine or a holy <erelease>place available?",
    ),
];

fn open(product: Product) -> Option<ProductMount> {
    let installs = Installs::from_env();
    if installs.root(product).is_none() {
        eprintln!("skipped: {} is not installed", product.name());
        return None;
    }
    Some(installs.open(product).unwrap())
}

/// One layer's own language file, alone in a view.
fn one_layer(mount: &ProductMount, layer: Layer) -> Texts {
    let path = sf2_data::layers::language_path(layer, "english");
    let bytes = mount.read(&path).unwrap();
    let database = Database::from_bytes(&bytes).unwrap();
    let mut texts = Texts::empty(TextLanguage::english());
    texts.add_layer(layer, &database);
    texts
}

/// The call names that pass a text tag to the script engine (SF2-TEXT-TAG-SOURCES).
const TEXT_CALLS: [&[u8]; 3] = [
    b"CScriptActionSay",
    b"CScriptActionCutSceneSay",
    b"CScriptActionCutSceneOutCry",
];

/// Every text tag of the Lua scripts under `prefix`, duplicates included.
///
/// The mount keys are lower-cased with backslashes (`Mount::keys`), so the prefix is normalised the
/// same way.
fn tags_under(mount: &ProductMount, prefix: &str) -> Vec<String> {
    let prefix = prefix.replace('/', "\\").to_ascii_lowercase();
    let mut tags = Vec::new();
    for key in mount.mount().keys() {
        if !key.starts_with(prefix.as_str()) || !key.ends_with(".lua") {
            continue;
        }
        let Ok(bytes) = mount.read(key) else {
            continue;
        };
        scan_calls(&bytes, &mut tags);
    }
    tags
}

/// Every text tag under `prefix`, read from **every archive copy** — the way the lane probe read
/// the pak index, so the 2,857 of SF2-TEXT-TAG-SOURCES can be asserted. The mounted overlay answers
/// from the last copy of a file only, which is what the game reads ([`tags_under`]).
fn tags_every_copy(mount: &ProductMount, prefix: &str) -> Vec<String> {
    let prefix = prefix.replace('/', "\\").to_ascii_lowercase();
    let mut tags = Vec::new();
    for archive in mount.mount().archives() {
        for entry in archive.entries() {
            let name = entry.name().replace('/', "\\").to_ascii_lowercase();
            if !name.starts_with(prefix.as_str()) || !name.ends_with(".lua") {
                continue;
            }
            if let Ok(bytes) = archive.read_entry(entry) {
                scan_calls(&bytes, &mut tags);
            }
        }
    }
    tags
}

/// The second string literal of every `CScriptActionSay` / `CutSceneSay` / `CutSceneOutCry` call.
///
/// The scripts are cp1252, so a byte is a character (one byte per char, no decode) and the scan never
/// needs a UTF-8 boundary; every read is a checked `get`.
fn scan_calls(bytes: &[u8], tags: &mut Vec<String>) {
    let mut at = 0usize;
    while at < bytes.len() {
        let Some(length) = TEXT_CALLS.iter().find_map(|name| {
            let starts = bytes
                .get(at..at.saturating_add(name.len()))
                .is_some_and(|window| window == *name);
            let boundary = match at.checked_sub(1).and_then(|i| bytes.get(i)) {
                None => true,
                Some(before) => !before.is_ascii_alphanumeric() && *before != b'_',
            };
            (starts && boundary).then_some(name.len())
        }) else {
            at += 1;
            continue;
        };
        at += length;
        while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
            at += 1;
        }
        if bytes.get(at) != Some(&b'(') {
            continue;
        }
        let (arguments, end) = call_literals(bytes, at.saturating_add(1));
        if let Some(tag) = arguments.get(1) {
            tags.push(tag.clone());
        }
        at = end.max(at.saturating_add(1));
    }
}

/// The string literals of an argument list, and the offset just past its closing paren.
fn call_literals(bytes: &[u8], mut at: usize) -> (Vec<String>, usize) {
    let mut literals = Vec::new();
    let mut depth = 1usize;
    while let Some(byte) = bytes.get(at).copied() {
        match byte {
            b'(' => {
                depth += 1;
                at += 1;
            }
            b')' => {
                depth = depth.saturating_sub(1);
                at += 1;
                if depth == 0 {
                    return (literals, at);
                }
            }
            b'"' | b'\'' => {
                let quote = byte;
                at += 1;
                let mut text = String::new();
                while let Some(inner) = bytes.get(at).copied() {
                    if inner == b'\\' {
                        if let Some(escaped) = bytes.get(at + 1) {
                            text.push(char::from(*escaped));
                            at += 2;
                            continue;
                        }
                        at += 1;
                        break;
                    }
                    at += 1;
                    if inner == quote {
                        break;
                    }
                    text.push(char::from(inner));
                }
                literals.push(text);
            }
            _ => at += 1,
        }
    }
    (literals, at)
}

/// How many of a unit chunk's ids the language table lists, and how many of those spell the editor
/// name unchanged (SF2-TEXT-NAME's counts).
fn shown_editor_pairs<'a>(
    stack: &LayerStack,
    chunk: u16,
    shown: impl Fn(u32) -> Option<&'a str>,
) -> (usize, usize) {
    let mut shared = 0;
    let mut identical = 0;
    for record in stack.iter_chunk(chunk) {
        let Some(unit) = UnitShare::of(record.record) else {
            continue;
        };
        let Some(editor) = unit.display_name() else {
            continue;
        };
        if let Some(name) = shown(record.id) {
            shared += 1;
            if name == editor {
                identical += 1;
            }
        }
    }
    (shared, identical)
}

#[test]
fn the_gold_language_files_hold_the_measured_counts() {
    let Some(mount) = open(Product::Gold) else {
        return;
    };
    let base = one_layer(&mount, Layer::Base);
    assert!(base.skipped().is_empty(), "{:?}", base.skipped());
    assert_eq!(base.dialog_record_count(), 4_988, "9050 records, base");
    assert_eq!(base.dialog_count(), 4_988, "every 9050 tag is unique");
    assert_eq!(base.ui_count(), 1_072, "9003 keys, base");

    let addon1 = one_layer(&mount, Layer::Addon1);
    assert!(addon1.skipped().is_empty(), "{:?}", addon1.skipped());
    assert_eq!(addon1.dialog_record_count(), 3_938);
    assert_eq!(addon1.ui_count(), 112);

    let all = Texts::from_mount(&mount, TextLanguage::english()).unwrap();
    assert_eq!(all.layers(), [Layer::Base, Layer::Addon1]);
    assert_eq!(all.dialog_record_count(), 8_926);
    assert_eq!(all.ui_count(), 1_184);
    // The language layers append: no key is listed by both files (SF2-TEXT-LAYER).
    let base_tags: BTreeSet<&str> = base.dialog_tags().collect();
    let addon1_tags: BTreeSet<&str> = addon1.dialog_tags().collect();
    assert!(base_tags.is_disjoint(&addon1_tags));
    let base_keys: BTreeSet<&str> = base.ui_keys().collect();
    let addon1_keys: BTreeSet<&str> = addon1.ui_keys().collect();
    assert!(base_keys.is_disjoint(&addon1_keys));
}

/// (keys, records) of every id-keyed table, per layer (SF2-TEXT-DOMAIN, `out/collide.txt`).
#[test]
fn the_nineteen_id_tables_hold_the_measured_counts() {
    const BASE: [(TextTable, usize, usize); 16] = [
        (TextTable::Ability, 397, 397),
        (TextTable::NpcBuilding, 25, 25),
        (TextTable::RtsBuilding, 64, 64),
        (TextTable::BuildingUpgrade, 37, 37),
        (TextTable::EquipmentItem, 416, 416),
        (TextTable::MiscItem, 246, 246),
        (TextTable::Object, 87, 87),
        (TextTable::Skill, 115, 115),
        (TextTable::Spell, 284, 284),
        (TextTable::Hero, 70, 70),
        (TextTable::NpcUnit, 694, 694),
        (TextTable::RtsUnit, 67, 67),
        (TextTable::Quest, 596, 598),
        (TextTable::GenericItem, 241, 241),
        (TextTable::ItemPrefix, 61, 366),
        (TextTable::ItemSuffix, 313, 313),
    ];
    const ADDON1: [(TextTable, usize, usize); 8] = [
        (TextTable::Ability, 46, 46),
        (TextTable::NpcBuilding, 6, 6),
        (TextTable::RtsBuilding, 13, 13),
        (TextTable::BuildingUpgrade, 13, 13),
        (TextTable::EquipmentItem, 288, 288),
        (TextTable::MiscItem, 147, 147),
        (TextTable::Object, 49, 49),
        (TextTable::Quest, 338, 338),
    ];
    let Some(mount) = open(Product::Gold) else {
        return;
    };
    let base = one_layer(&mount, Layer::Base);
    for (table, keys, records) in BASE {
        let rows = base
            .table(table)
            .unwrap_or_else(|| panic!("{table:?} is not in the file"));
        assert_eq!(rows.key_count(), keys, "{table:?} keys, base");
        assert_eq!(rows.record_count(), records, "{table:?} records, base");
    }
    // The two add-on-only tables are empty in the base file.
    for table in [TextTable::UnitUpgrade, TextTable::ItemSet, TextTable::Empty] {
        assert_eq!(
            base.table(table).map_or(0, |t| t.record_count()),
            0,
            "{table:?}"
        );
    }

    let addon1 = one_layer(&mount, Layer::Addon1);
    for (table, keys, records) in ADDON1 {
        let rows = addon1.table(table).unwrap();
        assert_eq!(rows.key_count(), keys, "{table:?} keys, addon1");
        assert_eq!(rows.record_count(), records, "{table:?} records, addon1");
    }
    assert_eq!(
        addon1.table(TextTable::UnitUpgrade).unwrap().record_count(),
        10
    );
    assert_eq!(addon1.table(TextTable::ItemSet).unwrap().record_count(), 20);

    // Every one of the 21 chunks reads on a shipped file; `src/plan.rs` lists all of them, three of
    // them since 2026-12-03.
    for layer in [Layer::Base, Layer::Addon1] {
        let texts = one_layer(&mount, layer);
        assert!(
            texts.skipped().is_empty(),
            "{layer:?}: {:?}",
            texts.skipped()
        );
        assert!(TEXT_CHUNKS.iter().all(|id| *id != 0));
    }
}

#[test]
fn the_twenty_p301_lines_are_their_golden_english_text() {
    let Some(mount) = open(Product::Gold) else {
        return;
    };
    let texts = Texts::from_mount(&mount, TextLanguage::english()).unwrap();
    for (tag, text) in P301_GOLDEN {
        assert_eq!(texts.dialog(tag), Some(text), "{tag}");
    }
    // The lookup is exact byte for byte (SF2-TEXT-TAG).
    assert_eq!(texts.dialog("p301_dlg_einar_002"), None);
}

#[test]
fn every_p301_tag_resolves_and_the_campaign_misses_show_the_fallback() {
    let Some(mount) = open(Product::Gold) else {
        return;
    };
    let texts = Texts::from_mount(&mount, TextLanguage::english()).unwrap();

    let p301 = tags_under(&mount, "base/map/campaign/p301_iron_fields/");
    let p301_tags: BTreeSet<&str> = p301.iter().map(String::as_str).collect();
    assert_eq!(p301_tags.len(), 62, "distinct P301 tags");
    for tag in &p301_tags {
        assert!(texts.has_dialog(tag), "{tag} does not resolve");
    }
    for (tag, _) in P301_GOLDEN {
        assert!(p301_tags.contains(tag), "{tag} is not used by P301");
    }

    let campaign = tags_under(&mount, "base/map/campaign/");
    let campaign_tags: BTreeSet<&str> = campaign.iter().map(String::as_str).collect();
    let every_copy = tags_every_copy(&mount, "base/map/campaign/");
    let every_tag: BTreeSet<&str> = every_copy.iter().map(String::as_str).collect();
    eprintln!(
        "campaign tags: overlay {} of every-copy {}",
        campaign_tags.len(),
        every_tag.len()
    );
    assert_eq!(
        every_tag.len(),
        2_857,
        "every pak copy, as the probe counted"
    );
    let misses: Vec<&str> = campaign_tags
        .iter()
        .copied()
        .filter(|tag| !texts.has_dialog(tag))
        .collect();
    eprintln!("overlay misses: {}", misses.len());
    assert_eq!(misses.len(), 70, "the campaign's unresolved tags");
    for tag in misses {
        let shown = texts.dialog_or(tag, "Ich verstehe gar nicht mehr!");
        assert_eq!(
            shown,
            format!("[{tag}] Ich verstehe gar nicht mehr!"),
            "the miss rule is [<tag>] <the script's text>"
        );
    }
}

#[test]
fn the_markup_splitter_counts_the_measured_cues_and_slots() {
    let Some(mount) = open(Product::Gold) else {
        return;
    };
    let base = one_layer(&mount, Layer::Base);

    // 1,203 of Gold base's 4,988 dialog lines carry at least one <…> expression cue.
    let mut with_markup = 0;
    let mut cues = 0;
    let mut breaks = 0;
    for row in base.string_table(DIALOG_CHUNK).unwrap().values().flatten() {
        let line = Line::parse(row.text().unwrap());
        if line.has_markup() {
            with_markup += 1;
        }
        cues += line.cues().count();
        breaks += line
            .spans()
            .iter()
            .filter(|span| matches!(span, Span::Break))
            .count();
    }
    assert_eq!(with_markup, 1_203);
    assert!(cues > 0);
    assert_eq!(breaks, 0, "a dialog line has no <BR>");

    // 9003: 104 line breaks (86 <BR>, 18 <br>) and the %1%..%5% slots 39/18/8/3/1.
    let mut slot_counts = [0usize; 6];
    let mut breaks = 0;
    for row in base.string_table(UI_CHUNK).unwrap().values().flatten() {
        let line = Line::parse(row.text().unwrap());
        for slot in line.slots() {
            if let Some(count) = slot_counts.get_mut(slot as usize) {
                *count += 1;
            }
        }
        breaks += line
            .spans()
            .iter()
            .filter(|span| matches!(span, Span::Break))
            .count();
    }
    assert_eq!(breaks, 104);
    assert_eq!(&slot_counts[1..], &[39, 18, 8, 3, 1][..]);

    // 9044: 236 of Gold base's 525 non-empty strings carry a %N% slot (the add-on file's own
    // strings are not part of the measured pair).
    let mut strings = 0;
    let mut with_slot = 0;
    let table = base.table(TextTable::Spell).unwrap();
    for id in table.ids() {
        for row in table.rows(id) {
            for text in row.strings() {
                if text.is_empty() {
                    continue;
                }
                strings += 1;
                if Line::parse(text).slots().next().is_some() {
                    with_slot += 1;
                }
            }
        }
    }
    assert_eq!((strings, with_slot), (525, 236));
}

#[test]
fn the_quest_graph_joins_its_text_for_596_of_598_quests() {
    let Some(mount) = open(Product::Gold) else {
        return;
    };
    let stack = LayerStack::from_mount(&mount).unwrap();
    let base = one_layer(&mount, Layer::Base);
    let quest_graph = stack.database(Layer::Base).unwrap();
    let quests: BTreeSet<u32> = quest_graph
        .records(9025)
        .unwrap()
        .iter()
        .filter_map(|record| sf2_data::layers::record_key(9025, record))
        .collect();
    assert_eq!(quests.len(), 598);
    let text = base.table(TextTable::Quest).unwrap();
    assert_eq!(text.key_count(), 596, "9048 keys");
    assert_eq!(text.record_count(), 598, "9048 records (two share an id)");
    let joined = quests
        .iter()
        .filter(|id| base.quest_text(**id).is_some())
        .count();
    assert_eq!(joined, 596);
    let castle = base.quest_text(33).unwrap();
    assert_eq!(castle.title, "On the Way to the Falcons of Norimar");
    assert!(castle
        .description
        .starts_with("At the foot of the Windwall Mountains"));
}

#[test]
fn a_units_shown_name_is_the_language_name_not_the_editor_name() {
    let Some(mount) = open(Product::Gold) else {
        return;
    };
    let stack = LayerStack::from_mount(&mount).unwrap();
    let base = one_layer(&mount, Layer::Base);
    let unit = stack
        .iter_chunk(9005)
        .find(|r| r.id == 77)
        .and_then(|r| UnitShare::of(r.record))
        .unwrap();
    assert_eq!(unit.display_name(), Some("Bear_Brown"));
    assert_eq!(base.unit_name(77), Some("Brown Bear"));

    assert_eq!(
        shown_editor_pairs(&stack, 9005, |id| base.npc_unit_name(id)),
        (694, 126),
        "9005 x 9046"
    );
    assert_eq!(
        shown_editor_pairs(&stack, 9006, |id| base.rts_unit_name(id)),
        (67, 9),
        "9006 x 9047"
    );
    let mut shared = 0;
    let mut identical = 0;
    for r in stack.iter_chunk(9049) {
        let Some(hero) = UnitShare::of(r.record) else {
            continue;
        };
        let Some(editor) = hero.display_name() else {
            continue;
        };
        if let Some(shown) = base.hero_name(r.id) {
            shared += 1;
            if shown == editor {
                identical += 1;
            }
        }
    }
    assert_eq!((shared, identical), (70, 0), "9049 x 9045");
}

#[test]
fn every_shipped_language_loads_and_resolves_the_p301_tags() {
    for (product, speech) in [
        (Product::Gold, "english"),
        (Product::FaithInDestiny, "german"),
        (Product::DemonsOfThePast, "german"),
    ] {
        let Some(mount) = open(product) else {
            continue;
        };
        // The speech language is the install's own `language.xml`; the text language is the port's
        // setting and defaults to English (owner decision, SF2-TEXT-SETTINGS).
        assert_eq!(
            text::language::SpeechLanguage::installed(&mount).as_str(),
            speech,
            "{}",
            product.name()
        );
        assert_eq!(TextLanguage::default().as_str(), "english");

        let languages = text::shipped(&mount);
        eprintln!(
            "{}: languages {:?}",
            product.name(),
            languages
                .iter()
                .map(TextLanguage::as_str)
                .collect::<Vec<_>>()
        );
        assert_eq!(languages.len(), 7, "{}", product.name());
        for language in &languages {
            let texts = Texts::from_mount(&mount, language.clone()).unwrap();
            assert!(
                texts.skipped().is_empty(),
                "{} {:?}: {:?}",
                product.name(),
                language.as_str(),
                texts.skipped()
            );
            assert!(texts.dialog_count() > 1_000, "{language}");
            assert!(texts.ui_count() > 40, "{language}");
            // Every language file is a full 21-chunk database, but Demons of the Past's Italian file
            // is a **partial localisation**: its base layer holds 1,111 of 4,988 dialog rows and
            // answers none of the 20 P301 tags, so a script running in Italian shows the miss rule
            // with its own text. Every other language answers all 20 (measured by
            // `target\probe_text4.py`, 2026-12-03).
            let expected = if product == Product::DemonsOfThePast && language.as_str() == "Italiano"
            {
                0
            } else {
                20
            };
            let resolved = P301_GOLDEN
                .iter()
                .filter(|(tag, _)| texts.has_dialog(tag))
                .count();
            assert_eq!(
                resolved,
                expected,
                "{} {language}: {resolved} of the 20 P301 tags resolve",
                product.name()
            );
        }
        assert!(
            languages.iter().any(|l| {
                l.as_str().eq_ignore_ascii_case("italien")
                    || l.as_str().eq_ignore_ascii_case("italiano")
            }),
            "the Italian file is spelled per product: {:?}",
            languages
                .iter()
                .map(TextLanguage::as_str)
                .collect::<Vec<_>>()
        );
    }
}

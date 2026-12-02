// SPDX-License-Identifier: GPL-3.0-or-later
//! The registry's invariants, the format's warnings, and the determinism rule.
//!
//! These tests are the contract the moved constants rely on: a key is unique, typed and documented;
//! a bad line warns and does nothing; the last layer wins; and the player's file cannot set a value
//! the simulation reads.

#![allow(clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use crate::keys::{self, DefaultValue, Key, Kind, Scope, Section};
use crate::parse::{parse_layer, parse_layer_in};
use crate::resolve::{resolve, resolve_in, Layer, Origin};
use crate::values::{Config, Value};

/// One synthetic key set: a rules key and a presentation key, both in the camera section. The real
/// registry has no rules key yet (`docs/MODS.md` 6.5), so the rule is proven on this small table.
fn synthetic() -> [Key; 2] {
    [
        Key {
            section: Section::Camera,
            key: "ease_seconds",
            kind: Kind::F32,
            default: DefaultValue::F32(0.3),
            scope: Scope::Presentation,
            meaning: "Test: a presentation value.",
        },
        Key {
            section: Section::Camera,
            key: "attack_rate",
            kind: Kind::F32,
            default: DefaultValue::F32(1.0),
            scope: Scope::Rules,
            meaning: "Test: a value the simulation reads.",
        },
    ]
}

#[test]
fn every_key_is_unique_typed_and_documented() {
    let mut paths: Vec<String> = Vec::new();
    for key in keys::all() {
        let path = key.path();
        assert!(!paths.contains(&path), "{path} is in the registry twice");
        paths.push(path);

        assert!(
            key.meaning.len() > 12,
            "{} has no meaning worth printing",
            key.path()
        );
        assert!(
            key.meaning.ends_with('.'),
            "{}'s meaning is not a sentence",
            key.path()
        );
        assert_eq!(
            key.kind,
            key.default.kind(),
            "{}: kind and default disagree",
            key.path()
        );
        assert!(
            key.key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
            "{}: a key is lowercase snake_case",
            key.path()
        );
        if let DefaultValue::F32List(list) = key.default {
            assert!(
                !list.is_empty(),
                "{}: an empty list is not a value",
                key.path()
            );
        }
        if let DefaultValue::F32(value) = key.default {
            assert!(value.is_finite(), "{}: a default is finite", key.path());
        }
    }
    assert_eq!(paths.len(), keys::count(), "count() and all() disagree");
}

/// The section table the reference prints and the slices the parser searches name the same keys in
/// the same order: a key cannot be listed in one and forgotten in the other.
#[test]
fn the_reference_table_and_the_parser_table_agree() {
    let from_sections: Vec<&[Key]> = keys::SECTIONS.iter().map(|(_, _, keys)| *keys).collect();
    assert_eq!(from_sections, keys::KEY_SLICES);
    assert_eq!(
        keys::SECTIONS
            .iter()
            .map(|(section, _, _)| *section)
            .collect::<Vec<_>>(),
        Section::ALL.to_vec()
    );
}

/// The counts the report quotes, pinned: a key that moves out of a section changes this test.
#[test]
fn the_sections_hold_the_documented_counts() {
    let counts: Vec<(Section, usize)> = keys::SECTIONS
        .iter()
        .map(|(section, _, keys)| (*section, keys.len()))
        .collect();
    assert_eq!(
        counts,
        vec![
            (Section::Camera, 29),
            (Section::Input, 6),
            (Section::Audio, 5),
            (Section::Weather, 19),
            (Section::Effects, 2),
            (Section::Render, 4),
            (Section::Combat, 12),
            (Section::Loot, 3),
            (Section::Campaign, 2),
            (Section::Fog, 1),
            (Section::Rts, 4),
            (Section::Sim, 6),
            (Section::Light, 11),
            (Section::Net, 6),
        ]
    );
    assert_eq!(keys::count(), 110);
}

#[test]
fn a_key_is_found_by_its_file_spelling() {
    let key = keys::find(Section::Camera, "ease_seconds").expect("camera.ease_seconds");
    assert_eq!(key, keys::camera::EASE_SECONDS);
    assert!(keys::find(Section::Camera, "EaseSeconds").is_none());
    assert!(keys::find(Section::Audio, "ease_seconds").is_none());
    assert_eq!(
        keys::find(Section::Camera, "ease_seconds").map(Key::path),
        Some("camera.ease_seconds".to_string())
    );
}

#[test]
fn a_line_sets_its_key_and_a_comment_or_blank_line_does_nothing() {
    let text = "\u{feff}# a comment\n\n   \n; another\ncamera.ease_seconds = 0.9  # a trailing note\naudio.max_voices=32\n";
    let (settings, problems) = parse_layer(text);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(settings.len(), 2);
    assert_eq!(
        settings.first().map(|s| s.value.clone()),
        Some(Value::F32(0.9))
    );
    assert_eq!(settings.get(1).map(|s| s.line), Some(6));
    assert_eq!(
        settings.get(1).map(|s| s.value.clone()),
        Some(Value::Int(32))
    );
    // The key's own name in file spelling, whatever case the line used.
    let (settings, _) = parse_layer("CAMERA.ZOOM_DISTANCE = 10, 20, 30, 40\n");
    assert_eq!(settings.len(), 1);
    assert_eq!(
        settings.first().map(|s| s.value.clone()),
        Some(Value::F32List(vec![10.0, 20.0, 30.0, 40.0]))
    );
    let (settings, _) = parse_layer("audio.sample_rate = 48000\n");
    assert_eq!(
        settings.first().map(|s| s.key),
        Some(keys::audio::SAMPLE_RATE)
    );
    // A semicolon inside a quoted text value is not a comment.
    let (settings, _) = parse_layer("effects.veil_fade_seconds = 0.5 ; note\n");
    assert_eq!(settings.len(), 1);
}

#[test]
fn unknown_keys_wrong_values_and_duplicates_are_warnings_not_errors() {
    let text = "\
nosection = 1
camera.nope = 2
weather.max_voices = 3
camera.ease_seconds = fast
camera.zoom_distance = 1, 2
input.object_pick_radius = 1.5
camera.ease_seconds = 0.4
camera.ease_seconds = 0.45
input.select_slack = 7
";
    let (settings, problems) = parse_layer(text);
    // Six lines are refused; the valid ones survive, and the duplicate still applies (the later
    // value wins) with a note.
    assert_eq!(settings.len(), 3);
    assert_eq!(
        settings
            .iter()
            .filter(|s| s.key == keys::camera::EASE_SECONDS)
            .filter_map(|s| match s.value {
                Value::F32(v) => Some(v),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec![0.4, 0.45]
    );
    assert_eq!(
        settings
            .iter()
            .find(|s| s.key == keys::input::SELECT_SLACK)
            .map(|s| s.value.clone()),
        Some(Value::F32(7.0))
    );
    assert_eq!(problems.len(), 7, "{problems:?}");
    let messages: Vec<String> = problems.into_iter().map(|p| p.message).collect();
    assert!(messages.iter().any(|m| m.contains("no section")));
    assert!(messages.iter().any(|m| m.contains("unknown key")));
    assert!(messages.iter().any(|m| m.contains("is not a number")));
    assert!(messages.iter().any(|m| m.contains("expects 4")));
    assert!(messages.iter().any(|m| m.contains("is not a whole number")));
    assert!(messages.iter().any(|m| m.contains("already given")));
    // The section name is not case-sensitive; the key is not required to be either.
    let (settings, problems) = parse_layer("Camera.Ease_Seconds = 0.2\n");
    assert!(problems.is_empty());
    assert_eq!(settings.len(), 1);
}

#[test]
fn a_layer_with_nothing_in_it_is_the_defaults() {
    let resolution = resolve(&[]);
    assert_eq!(resolution.applied_count(), 0);
    assert!(resolution.diagnostics.is_empty());
    for key in keys::all() {
        assert_eq!(
            resolution.config.get(key).map(Value::render),
            Some(key.default_text()),
            "{}",
            key.path()
        );
    }
}

#[test]
fn the_last_layer_wins_and_the_user_file_comes_last_by_convention() {
    let layers = vec![
        Layer::of_mod(
            "a_mod",
            std::path::Path::new("mods/a"),
            "camera.ease_seconds = 0.5\n".to_string(),
        ),
        Layer::of_mod(
            "later_mod",
            std::path::Path::new("mods/b"),
            "camera.ease_seconds = 0.6\n".to_string(),
        ),
        Layer::of_user(
            std::path::Path::new("tuning.conf"),
            "camera.ease_seconds = 0.7\naudio.max_voices = 96\n".to_string(),
        ),
    ];
    let resolution = resolve(&layers);
    assert!(resolution.diagnostics.is_empty());
    assert_eq!(resolution.config.f32(keys::camera::EASE_SECONDS), 0.7);
    assert_eq!(resolution.config.usize(keys::audio::MAX_VOICES), 96);
    assert_eq!(resolution.applied_count(), 4);
    // Later duplicates are listed too: the report says where each value came from.
    assert!(resolution.applied_report().contains("later_mod"));
}

/// The determinism contract: a `rules` value comes from a mod and never from the player's file.
#[test]
fn the_user_file_cannot_set_a_rule_but_a_mod_can() {
    let keys = synthetic();
    let registry = [&keys[..]];

    let user_only = vec![Layer::of_user(
        std::path::Path::new("tuning.conf"),
        "camera.attack_rate = 4.0\ncamera.ease_seconds = 0.8\n".to_string(),
    )];
    let resolution = resolve_in(&user_only, &registry);
    assert_eq!(
        resolution.config.f32(keys[1]),
        1.0,
        "the user file changed a rule"
    );
    assert_eq!(resolution.config.f32(keys[0]), 0.8);
    assert_eq!(resolution.diagnostics.len(), 1);
    let warning = resolution
        .diagnostics
        .first()
        .map(|d| d.render())
        .unwrap_or_default();
    assert!(warning.contains("camera.attack_rate"), "{warning}");
    assert!(warning.contains("only a mod"), "{warning}");

    let mod_and_user = vec![
        Layer::of_mod(
            "balance",
            std::path::Path::new("mods/balance"),
            "camera.attack_rate = 2.0\n".to_string(),
        ),
        user_only
            .first()
            .cloned()
            .unwrap_or_else(|| Layer::of_user(std::path::Path::new("tuning.conf"), String::new())),
    ];
    let resolution = resolve_in(&mod_and_user, &registry);
    assert_eq!(
        resolution.config.f32(keys[1]),
        2.0,
        "the mod's rule applies, the user's does not"
    );
    assert_eq!(resolution.config.f32(keys[0]), 0.8);
}

#[test]
fn a_mod_file_over_the_real_registry_is_warned_about_but_loads() {
    // A mod written for a newer build: its unknown key warns, its known keys apply.
    let resolution = resolve(&[Layer::of_mod(
        "future",
        std::path::Path::new("mods/future"),
        "weather.tomorrow_rate = 1\nweather.snow_accum_rate = 0.02\n".to_string(),
    )]);
    assert_eq!(resolution.config.f32(keys::weather::SNOW_ACCUM_RATE), 0.02);
    assert_eq!(resolution.diagnostics.len(), 1);
    assert_eq!(resolution.diagnostics.first().map(|d| d.line), Some(1));
    assert_eq!(
        resolution.diagnostics.first().map(|d| d.source.as_str()),
        Some("mod \"future\" (mods/future)")
    );
}

#[test]
fn a_value_renders_the_way_it_reads_back() {
    let cases = [
        Value::F32(0.3),
        Value::F32(-1.483_529_8),
        Value::F32List(vec![15.0, 30.0, 45.0, 45.0]),
        Value::Int(44_100),
        Value::Bool(false),
        Value::Text("a b".to_string()),
    ];
    for value in cases {
        let rendered = value.render();
        assert!(!rendered.is_empty());
        if let Value::F32(v) = value {
            let back: f32 = rendered.parse().unwrap_or(f32::NAN);
            assert_eq!(back.to_bits(), v.to_bits(), "{rendered}");
        }
    }
}

#[test]
fn a_config_rejects_the_wrong_kind_and_the_wrong_length() {
    let mut config = Config::defaults();
    assert!(!config.set(keys::camera::EASE_SECONDS, Value::Int(1)));
    assert!(!config.set(keys::camera::ZOOM_DISTANCE, Value::F32List(vec![1.0, 2.0])));
    assert!(config.set(
        keys::camera::ZOOM_DISTANCE,
        Value::F32List(vec![1.0, 2.0, 3.0, 4.0])
    ));
    assert_eq!(config.f32(keys::camera::EASE_SECONDS), 0.3);
}

/// The process-wide set: install reads back, clear returns to the defaults. Only this test touches
/// the globals, so it cannot race another test.
#[test]
fn install_reads_back_and_clear_returns_to_the_defaults() {
    assert!(crate::active().is_none());
    let mut config = Config::defaults();
    assert!(config.set(keys::audio::MAX_VOICES, Value::Int(96)));
    crate::install(config);
    assert_eq!(crate::usize(keys::audio::MAX_VOICES), 96);
    assert_eq!(crate::f32(keys::camera::EASE_SECONDS), 0.3);
    crate::clear();
    assert_eq!(crate::usize(keys::audio::MAX_VOICES), 64);
}

#[test]
fn an_unknown_section_lists_the_sections_it_could_mean() {
    let (settings, problems) = parse_layer("camer.ease_seconds = 1\n");
    assert!(settings.is_empty());
    let message = problems
        .first()
        .map(|p| p.message.clone())
        .unwrap_or_default();
    assert!(message.contains("camera"), "{message}");
}

#[test]
fn the_parser_takes_another_table() {
    let keys = synthetic();
    let registry = [&keys[..]];
    let (settings, problems) = parse_layer_in(
        "camera.attack_rate = 3\ncamera.ease_seconds = 0.1\n",
        &registry,
    );
    assert!(problems.is_empty());
    assert_eq!(settings.len(), 2);
    assert_eq!(settings.first().map(|s| s.key), Some(keys[1]));
    assert_eq!(
        Origin::Mod {
            id: "m".to_string(),
            path: std::path::PathBuf::from("mods/m"),
        }
        .label(),
        "mod \"m\" (mods/m)"
    );
}

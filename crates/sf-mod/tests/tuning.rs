// SPDX-License-Identifier: GPL-3.0-or-later
//! The tuning layers a mod contributes (`docs/MODS.md` 6): collection, load order, and what a
//! broken file does.
//!
//! Every tree is authored here in a scratch folder, so no installation is needed.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_config::{resolve, Layer, Origin};
use sf_mod::{tuning_layers, LoadPlan, TUNING_MAX_BYTES};
use std::path::{Path, PathBuf};

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sf-mod-tuning-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn write(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&path, bytes).unwrap();
}

fn manifest(root: &Path, name: &str, id: &str) {
    write(
        root,
        &format!("{name}/sfmod.json"),
        format!(r#"{{ "id": "{id}", "name": "{id}" }}"#).as_bytes(),
    );
}

fn list(root: &Path, entries: &[(&str, &str)]) {
    let mods: Vec<String> = entries
        .iter()
        .map(|(id, path)| format!(r#"{{ "id": "{id}", "path": "{path}" }}"#))
        .collect();
    write(
        root,
        "mods.json",
        format!(r#"{{ "mods": [{}] }}"#, mods.join(", ")).as_bytes(),
    );
}

fn plan(root: &Path) -> LoadPlan {
    match LoadPlan::build(root) {
        Ok(Ok(plan)) => plan,
        other => panic!("the list did not plan: {other:?}"),
    }
}

/// Two mods carry a tuning file, one does not: the layers come in load order and only the two
/// appear. A mod without one is normal, not a note.
#[test]
fn the_layers_follow_the_load_order() {
    let root = scratch("order");
    manifest(&root, "first", "first");
    manifest(&root, "second", "second");
    manifest(&root, "silent", "silent");
    write(&root, "first/tuning.conf", b"camera.ease_seconds = 0.5\n");
    write(&root, "second/tuning.conf", b"camera.ease_seconds = 0.7\n");
    list(
        &root,
        &[
            ("first", "first"),
            ("second", "second"),
            ("silent", "silent"),
        ],
    );

    let plan = plan(&root);
    let tuning = tuning_layers(&plan);
    assert_eq!(tuning.mod_ids(), vec!["first", "second"]);
    assert!(tuning.notes.is_empty(), "{:?}", tuning.notes);
    assert_eq!(
        tuning.layers.first().map(|l| &l.origin),
        Some(&Origin::Mod {
            id: "first".to_string(),
            path: root.join("first"),
        })
    );

    // Resolved in load order, the later mod wins, as the data overlays do.
    let resolution = resolve(&tuning.layers);
    assert!(
        resolution.diagnostics.is_empty(),
        "{:?}",
        resolution.diagnostics
    );
    assert_eq!(resolution.config.f32(sf_config::camera::EASE_SECONDS), 0.7);
    assert!(resolution.applied_report().contains("second"));
}

/// A file over the bound is left out with a note; a mod with no file is skipped without one.
#[test]
fn an_oversized_file_is_named_and_ignored() {
    let root = scratch("oversized");
    manifest(&root, "big", "big");
    manifest(&root, "plain", "plain");
    let mut big = Vec::new();
    big.extend_from_slice(b"camera.ease_seconds = 0.5\n");
    big.resize(usize::try_from(TUNING_MAX_BYTES).unwrap_or(0) + 16, b' ');
    write(&root, "big/tuning.conf", &big);
    list(&root, &[("big", "big"), ("plain", "plain")]);

    let tuning = tuning_layers(&plan(&root));
    assert!(tuning.is_empty());
    assert_eq!(tuning.notes.len(), 1);
    let note = tuning.notes.first().cloned().unwrap_or_default();
    assert!(note.contains("\"big\""), "{note}");
    assert!(note.contains("maximum"), "{note}");
}

/// The player's layer wins over a mod's for a presentation key, and the resolution names both
/// sources; this is the app's composition (user file last), proven on the crate boundary.
#[test]
fn the_player_file_goes_last_over_a_mod_layer() {
    let root = scratch("user_last");
    manifest(&root, "look", "look");
    write(
        &root,
        "look/tuning.conf",
        b"camera.ease_seconds = 0.5\naudio.max_voices = 32\n",
    );
    list(&root, &[("look", "look")]);

    let mut layers = tuning_layers(&plan(&root)).layers;
    layers.push(Layer::of_user(
        Path::new("C:/OpenForce/tuning.conf"),
        "camera.ease_seconds = 0.9\n".to_string(),
    ));
    let resolution = resolve(&layers);
    assert!(resolution.diagnostics.is_empty());
    assert_eq!(
        resolution.config.f32(sf_config::camera::EASE_SECONDS),
        0.9,
        "the player's value wins"
    );
    assert_eq!(resolution.config.usize(sf_config::audio::MAX_VOICES), 32);
}

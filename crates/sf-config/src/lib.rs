// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-config — the tuning keys: the registry, the text format, the resolved values, and the one
//! process-wide set the code reads.
//!
//! # Where this crate sits, and why
//!
//! **Layer 0** in `xtask/src/layers.rs`, beside `sf-core`, with no dependency at all. The values it
//! holds are read by the presentation crates (`sf-render`, `sf-sound`) and by the application, and
//! the format is loaded by `sf-mod` — so the table must live **below** all of them, or `sf-mod`'s
//! load policy would have to leak into the renderer. The split is deliberate:
//!
//! * this crate owns the **registry** (what a key is called, its type, its default, its meaning, and
//!   whether the user file may set it) and the **format**;
//! * `sf-mod` owns the **layers a mod contributes** (`<mod folder>\tuning.conf`, in load order);
//! * the application owns the **user file** (`%LOCALAPPDATA%\OpenForce\tuning.conf`), resolves the
//!   layers and installs the result here.
//!
//! `docs/MODS.md` 6 is the design; this crate is its implementation.
//!
//! # Reading a value
//!
//! ```no_run
//! use sf_config::camera;
//!
//! let seconds = sf_config::f32(camera::EASE_SECONDS);
//! ```
//!
//! With nothing installed the helpers return the registry default, which is exactly the value the
//! code shipped with before the key existed. That is what makes the move of a constant a one-line
//! change with no behaviour change when no file is present.
//!
//! # Installing
//!
//! The application resolves the layers once at boot ([`resolve`]) and calls [`install`]. A second
//! install replaces the set (the options screen's "restart" path and the scenario harness use it).
//! A read never fails: no set installed, a poisoned lock or a key of the wrong kind all read as the
//! key's default.

pub mod keys;
pub mod parse;
pub mod reference;
pub mod resolve;
pub mod values;

#[cfg(test)]
mod tests;

pub use keys::{
    audio, camera, campaign, combat, count, effects, find_in, fog, input, light, loot, render, rts,
    sim, weather, DefaultValue, Key, Kind, Scope, Section, FILE_NAME, KEY_SLICES, REGISTRY_RULE,
    SECTIONS,
};
pub use parse::{parse_layer, parse_layer_in, Problem, Setting};
pub use reference::{reference, reference_conf};
pub use resolve::{
    resolve, resolve_in, Applied, Diagnostic, Layer, Origin, Resolution, RESOLVE_RULE,
};
pub use values::{Config, Value};

use std::sync::{Arc, RwLock};

/// The set the process reads: installed once at boot (again after a settings reload).
static ACTIVE: RwLock<Option<Arc<Config>>> = RwLock::new(None);

/// Install the resolved values; every later read sees them.
pub fn install(config: Config) -> Arc<Config> {
    let config = Arc::new(config);
    if let Ok(mut slot) = ACTIVE.write() {
        *slot = Some(Arc::clone(&config));
    }
    config
}

/// The installed values, when something installed them.
pub fn active() -> Option<Arc<Config>> {
    ACTIVE.read().ok().and_then(|slot| slot.clone())
}

/// Forget the installed set: every read returns a registry default again (the scenario harness's
/// "no tuning file" run).
pub fn clear() {
    if let Ok(mut slot) = ACTIVE.write() {
        *slot = None;
    }
}

// The per-type readers. Each one is the installed value, else the key's default: never a panic and
// never a silent zero when the key exists.

/// The float `key` holds (its default when nothing is installed).
pub fn f32(key: Key) -> f32 {
    match active() {
        Some(config) => config.f32(key),
        None => values::default_f32(key),
    }
}

/// The list `key` holds (its default when nothing is installed).
pub fn f32_list(key: Key) -> Vec<f32> {
    match active() {
        Some(config) => config.f32_list(key),
        None => values::default_f32_list(key),
    }
}

/// The list `key` holds as a fixed-size array (its default when nothing is installed). A list key's
/// length is part of its contract ([`Config::set`] refuses another), so the conversion is exact.
pub fn f32_array<const N: usize>(key: Key) -> [f32; N] {
    match f32_list(key).try_into() {
        Ok(array) => array,
        Err(_) => [0.0; N],
    }
}

/// The whole number `key` holds.
pub fn int(key: Key) -> i64 {
    match active() {
        Some(config) => config.int(key),
        None => values::default_int(key),
    }
}

/// The whole number `key` holds as a `u32`.
pub fn u32(key: Key) -> u32 {
    u32::try_from(int(key)).unwrap_or(0)
}

/// The whole number `key` holds as a `usize`.
pub fn usize(key: Key) -> usize {
    usize::try_from(int(key)).unwrap_or(0)
}

/// The switch `key` holds.
pub fn bool(key: Key) -> bool {
    match active() {
        Some(config) => config.bool(key),
        None => values::default_bool(key),
    }
}

/// The text `key` holds.
pub fn text(key: Key) -> String {
    match active() {
        Some(config) => config.text(key).to_string(),
        None => values::default_text(key).to_string(),
    }
}

/// The user file's path, `%LOCALAPPDATA%\OpenForce\tuning.conf` (`None` without `LOCALAPPDATA`).
pub fn user_path() -> Option<std::path::PathBuf> {
    keys::user_path()
}

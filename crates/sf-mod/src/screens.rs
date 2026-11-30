// SPDX-License-Identifier: GPL-3.0-or-later
//! SFSF custom loading screens — `sfsf/screens.json` (`docs/spec/SFSF-COMPAT.md` 3).
//!
//! The Spellforce Spell Framework lets a mod replace the loading screen a map shows: the mod
//! mounts one file at `sfsf/screens.json`, a single flat JSON object that maps a map name to the
//! `.msb` mesh file to show while that map loads. The framework's own loader
//! (`sf_screens_loader.h`) reads exactly that shape: map names are lower-cased, without a path
//! or an extension, and the value is the mesh file name.
//!
//! This module parses the same file into the same records. `ModSet::sfsf_screens` merges the
//! entries in load order. The native loading-screen renderer does not yet draw arbitrary `.msb`
//! backdrops, so this is the validated data hand-off rather than a rendering claim.

use serde_json::Value;
use std::collections::BTreeSet;

/// Where a mod mounts the file (relative to the mod folder, forward slashes).
pub const SFSF_SCREENS_FILE: &str = "sfsf/screens.json";

/// The most entries one file may declare. SFSF bounds its own array at 128.
pub const MAX_SCREENS: usize = 128;

/// The longest map name or mesh file name the parser keeps (SFSF's `SCREEN_*_NAME_LEN` is 128).
const MAX_NAME_BYTES: usize = 128;

/// One `map name -> loading screen mesh` pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenEntry {
    /// Lower-cased map name, no path or extension.
    pub map_name: String,
    /// The mesh file to show while that map loads.
    pub msb_file: String,
}

/// SFSF's lookup key: lower-case, no directory or extension, then the readable part after the
/// first underscore (`000_greyfell` and `Greyfell` name the same screen).
fn map_key(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase().replace('\\', "/");
    let file = lower.rsplit('/').next().unwrap_or(&lower);
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    stem.split_once('_')
        .map_or(stem, |(_, rest)| rest)
        .to_string()
}

/// Parse a `screens.json` image: one flat object of `"map name": "mesh file"` pairs.
///
/// Names are lower-cased on the way in, so a lookup is case-insensitive the way the framework's
/// is. The file must be a flat object of strings; an array, a nested object or a non-string
/// value is an error that names the entry. More than [`MAX_SCREENS`] entries is an error.
pub fn parse_screens_json(bytes: &[u8]) -> Result<Vec<ScreenEntry>, String> {
    let value: Value = serde_json::from_slice(bytes).map_err(|e| format!("not valid JSON: {e}"))?;
    let object = value.as_object().ok_or_else(|| {
        "screens.json must be a single JSON object of map name : mesh file".to_string()
    })?;
    if object.len() > MAX_SCREENS {
        return Err(format!(
            "screens.json has {} entries; the maximum is {MAX_SCREENS}",
            object.len()
        ));
    }
    let mut out = Vec::with_capacity(object.len());
    let mut seen = BTreeSet::new();
    for (name, msb) in object {
        if name.trim().is_empty() {
            return Err("screens.json has an empty map name".to_string());
        }
        let name = map_key(name);
        if name.is_empty() {
            return Err("screens.json has an empty map name after normalization".to_string());
        }
        if name.len() > MAX_NAME_BYTES {
            return Err(format!(
                "map name {name:?} is {} bytes; the maximum is {MAX_NAME_BYTES}",
                name.len()
            ));
        }
        let Value::String(msb) = msb else {
            return Err(format!(
                "the screen for map {name:?} must be a string, got {msb}"
            ));
        };
        let msb = msb.trim().to_string();
        if msb.is_empty() {
            return Err(format!("the screen for map {name:?} is empty"));
        }
        if msb.len() > MAX_NAME_BYTES {
            return Err(format!(
                "mesh file {msb:?} is {} bytes; the maximum is {MAX_NAME_BYTES}",
                msb.len()
            ));
        }
        if !msb.to_ascii_lowercase().ends_with(".msb") {
            return Err(format!(
                "the screen for map {name:?} is {msb:?}, which is not a .msb mesh"
            ));
        }
        if !seen.insert(name.clone()) {
            return Err(format!("screens.json lists map {name:?} twice"));
        }
        out.push(ScreenEntry {
            map_name: name,
            msb_file: msb,
        });
    }
    out.sort_by(|a, b| a.map_name.cmp(&b.map_name));
    Ok(out)
}

/// The mesh file `map` loads with, if the file names it. The lookup is case-insensitive; the
/// name is given without a path or an extension, as on the map list.
pub fn lookup<'a>(entries: &'a [ScreenEntry], map: &str) -> Option<&'a str> {
    let wanted = map_key(map);
    entries
        .iter()
        .find(|e| e.map_name == wanted)
        .map(|e| e.msb_file.as_str())
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_object_parses_with_lowercased_names() {
        let entries = parse_screens_json(
            br#"{"Greyfell": "loading_greyfell.msb", "liannon": "liannon_02.msb"}"#,
        )
        .expect("parses");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].map_name, "greyfell");
        assert_eq!(entries[0].msb_file, "loading_greyfell.msb");
        assert_eq!(
            lookup(&entries, "  GREYFELL "),
            Some("loading_greyfell.msb")
        );
        assert_eq!(
            lookup(&entries, "map\\000_Greyfell.map"),
            Some("loading_greyfell.msb")
        );
        assert_eq!(lookup(&entries, "unknown"), None);
    }

    #[test]
    fn a_non_object_or_non_string_is_an_error_that_names_it() {
        assert!(parse_screens_json(b"[]").is_err());
        assert!(parse_screens_json(br#"{"a": {"b": 1}}"#).is_err());
        let err = parse_screens_json(br#"{"map": 4}"#).unwrap_err();
        assert!(err.contains("\"map\""), "{err}");
        assert!(parse_screens_json(br#"{"map": "picture.tga"}"#)
            .unwrap_err()
            .contains(".msb"));
        assert!(
            parse_screens_json(br#"{"000_map": "a.msb", "map": "b.msb"}"#)
                .unwrap_err()
                .contains("twice")
        );
    }

    #[test]
    fn entry_counts_and_name_lengths_are_bounded() {
        let mut body = String::from("{");
        for i in 0..MAX_SCREENS + 1 {
            if i > 0 {
                body.push(',');
            }
            body.push_str(&format!("\"m{i}\": \"a.msb\""));
        }
        body.push('}');
        let err = parse_screens_json(body.as_bytes()).unwrap_err();
        assert!(err.contains("the maximum is"), "{err}");
        let long = format!("\"{}\": \"a.msb\"", "x".repeat(MAX_NAME_BYTES + 1));
        assert!(parse_screens_json(format!("{{{long}}}").as_bytes()).is_err());
    }
}

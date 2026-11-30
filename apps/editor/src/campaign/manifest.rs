// SPDX-License-Identifier: GPL-3.0-or-later
//! The custom campaign manifest of a mod (M-E9, round 59): `campaign.json` at the mod's root,
//! the file the game's Custom Campaigns screen reads (`docs/spec/MOD-02-CUSTOM-CAMPAIGNS.md`).
//!
//! A mod that adds maps to the chain (the Campaign tab's *add a map*) has data rows and maps but
//! nothing that makes the game offer it as a campaign; this is that file. The maps sit at
//! `map/<campaign_folder>/<stem>.map` of the mod, the scripts at `script/p<platform>/`, and the
//! manifest names the folder and the first map. The reader is `sf_mod::campaign` - the same one
//! the game uses - so a manifest written here is checked by the code that will load it.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

/// The manifest's file name at the mod's root.
pub const MANIFEST_NAME: &str = "campaign.json";

/// What the modder fills in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub author: String,
    pub description: String,
    /// The folder under `map/` the campaign's maps are in (also its save folder).
    pub campaign_folder: String,
    /// The first map's stem (no path, no `.map`).
    pub start_map: String,
    /// The save-identity id, 8..=23; empty lets the game pick one.
    pub avatar_type: Option<i16>,
}

impl Manifest {
    /// The manifest as JSON text, after the game's own checks.
    pub fn to_json(&self) -> Result<String, String> {
        let mut object = Map::new();
        object.insert("name".into(), json!(self.name));
        if !self.author.is_empty() {
            object.insert("author".into(), json!(self.author));
        }
        if !self.description.is_empty() {
            object.insert("description".into(), json!(self.description));
        }
        object.insert("campaign_folder".into(), json!(self.campaign_folder));
        object.insert("start_map".into(), json!(self.start_map));
        if let Some(avatar) = self.avatar_type {
            object.insert("avatar_type".into(), json!(avatar));
        }
        let text = serde_json::to_string_pretty(&Value::Object(object))
            .map_err(|e| format!("manifest: {e}"))?;
        let def = sf_mod::campaign::parse_manifest(text.as_bytes())?;
        if def.name.trim().is_empty() {
            return Err("name the campaign".to_string());
        }
        sf_mod::campaign::folder_violation(&def.campaign_folder)
            .map_err(|e| format!("campaign folder: {e}"))?;
        if !sf_mod::campaign::is_plain_name(&def.start_map) {
            return Err("the start map must be a plain map name".to_string());
        }
        if def.name != self.name || def.campaign_folder != self.campaign_folder {
            return Err("the name or folder is longer than the 63 bytes the game keeps".into());
        }
        if let Some(avatar) = def.avatar_type {
            if !(sf_mod::campaign::AVATAR_TYPE_MIN..=sf_mod::campaign::AVATAR_TYPE_MAX)
                .contains(&avatar)
            {
                return Err(format!(
                    "avatar type {avatar} must be {}..={}",
                    sf_mod::campaign::AVATAR_TYPE_MIN,
                    sf_mod::campaign::AVATAR_TYPE_MAX
                ));
            }
        }
        Ok(text)
    }

    /// The map file's place inside the mod.
    pub fn map_path(&self, mod_dir: &Path, stem: &str) -> PathBuf {
        mod_dir
            .join("map")
            .join(&self.campaign_folder)
            .join(format!("{stem}.map"))
    }

    /// Write `campaign.json` into `mod_dir`; refuses when the start map is not at its place yet.
    pub fn write(&self, mod_dir: &Path) -> Result<PathBuf, String> {
        let text = self.to_json()?;
        let start = self.map_path(mod_dir, &self.start_map);
        if !start.is_file() {
            return Err(format!(
                "the start map is not at {}; save the map there first",
                start.display()
            ));
        }
        let path = mod_dir.join(MANIFEST_NAME);
        crate::script::buffer::write_atomic(&path, text.as_bytes())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> Manifest {
        Manifest {
            name: "Ember Road".into(),
            author: "test".into(),
            description: "four maps".into(),
            campaign_folder: "EmberRoad".into(),
            start_map: "e1_Watchfire".into(),
            avatar_type: None,
        }
    }

    #[test]
    fn the_game_reader_accepts_what_is_written() {
        let text = manifest().to_json().expect("json");
        let def = sf_mod::campaign::parse_manifest(text.as_bytes()).expect("parse");
        assert_eq!(def.campaign_folder, "EmberRoad");
        assert_eq!(def.start_map, "e1_Watchfire");
    }

    #[test]
    fn a_reserved_folder_and_a_bad_avatar_are_refused() {
        let mut bad = manifest();
        bad.campaign_folder = "campaign2".into();
        assert!(bad.to_json().is_err());
        let mut bad = manifest();
        bad.avatar_type = Some(3);
        assert!(bad.to_json().is_err());
        let mut bad = manifest();
        bad.name = String::new();
        assert!(bad.to_json().is_err());
    }
}

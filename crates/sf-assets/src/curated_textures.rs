// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the curated textures live inside the game folder (`docs/spec/ASSETS-02-CURATED.md`,
//! `docs/spec/ASSETS-04-PACK.md`).
//!
//! `<gamedata>/textures/<stem>.ktx2` holds the converted install textures, written once by
//! `sfkit assets.convert`; `<gamedata>/textures_hd/<stem>.ktx2` (or `.png`, which the same
//! command converts in place) holds the upscaled ones. A stem is the texture's file name in
//! lower case without directory or extension, so one name serves `x.dds`, `x.tga` and the
//! engine's `x_l<level>` mip-suffix files alike.
//!
//! The bytes come from the folder's [`Sources`](super::source::Sources): the archive first,
//! then the loose folder. This module is names and paths; the KTX2 bytes are read by
//! `sf-image`.

use crate::gamedata::source::Sources;
use crate::gamedata::GamedataDir;
use std::collections::HashSet;
use std::path::PathBuf;

/// The folder name of the converted textures.
pub const TEXTURES_DIR: &str = "textures";

/// The folder name of the upscaled textures.
pub const TEXTURES_HD_DIR: &str = "textures_hd";

/// The converter's tool version, stamped on every manifest entry by `sfkit assets.convert`. Bumped
/// when the encoder, its settings, or the alpha/colour rules change; an entry stamped otherwise is
/// stale (r45: the owner's folder stayed at `texfmt-2` after the transparency fix).
///
/// `texfmt-8` adds the cut-out mask rule ([`sf_render::texprep::take_cut_out_mask`], assets21): an
/// HD copy of a cut-out draws the shipped cut-out's mask. The converter re-examines every HD
/// `texfmt-7` output for it and rewrites only the ones whose drawn set differs; the others are
/// re-stamped (`assets_convert::cut_out_mask_pending`).
pub const CONVERTER_TOOL: &str =
    "texfmt-8 bc7-basic alpha-repair soft-edge decontam cutout-mask zstd3";

/// The version before `texfmt-8` (ground19: the upscale's colour restoration reads every texel of
/// a ground level, not only the visible ones). An entry of it is current except an HD terrain level
/// (the colour restoration changed those) and an HD cut-out whose mask the `texfmt-8` rule changes
/// ([`entry_tool_is_current`], `assets_convert::cut_out_mask_pending`).
pub const CONVERTER_TOOL_PREVIOUS: &str =
    "texfmt-7 bc7-basic alpha-repair soft-edge decontam zstd3";

/// The **cut-out mask rule's** version (ASSETS-02-CR4, `texfmt-8`): an HD copy of a cut-out
/// draws every mask texel the shipped texture draws and no texel it leaves empty. An output
/// recorded with a lower version was made before the rule; a repair that names the rule flags
/// it. `0` means "not recorded" (an output of a pack that carries no per-output record), which a
/// rule-repair examines rather than trusting.
pub const MASK_RULE: u32 = 1;

/// The mask-rule version an output stamped `tool` was made with: the current one for the tool
/// string that names the rule (`cutout-mask`), 0 for an older or unknown one.
pub fn mask_rule_of_tool(tool: &str) -> u32 {
    if tool.split_whitespace().any(|word| word == "cutout-mask") {
        MASK_RULE
    } else {
        0
    }
}

/// Whether a texture stem is one level of a terrain ground (`landscape_<ground>_l<N>`, the files
/// of `texture/terrain/`; a `.tga` / `.dds` extension is ignored). Its alpha is data, not
/// coverage (see `sf_render::texprep::is_terrain_level`, which calls this).
pub fn is_terrain_level_stem(stem: &str) -> bool {
    let stem = stem.to_ascii_lowercase();
    let stem = stem
        .strip_suffix(".tga")
        .or_else(|| stem.strip_suffix(".dds"))
        .unwrap_or(&stem);
    let Some(rest) = stem.strip_prefix("landscape_") else {
        return false;
    };
    rest.rsplit_once("_l")
        .is_some_and(|(_, level)| !level.is_empty() && level.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether a texture stem is a terrain ground's picture: one of its levels
/// ([`is_terrain_level_stem`]) or the file the ground is drawn from,
/// `texture/landscape_island_<3 digits>_<kind>.dds` (MAP-01-T2). The alpha of both is the blend
/// strip, not coverage.
pub fn is_ground_stem(stem: &str) -> bool {
    let lower = stem.to_ascii_lowercase();
    is_terrain_level_stem(&lower)
        || lower
            .strip_prefix("landscape_island_")
            .and_then(|rest| rest.split_once('_'))
            .is_some_and(|(n, kind)| {
                n.len() == 3 && n.bytes().all(|b| b.is_ascii_digit()) && !kind.is_empty()
            })
}

/// Whether a manifest entry stamped `tool` is current for `key` (`hd:<stem>` for an HD source,
/// the plain stem for an install texture). An entry of the current converter is; an entry of the
/// previous one is too, except an HD terrain level, whose pixels the new colour restoration
/// changes (the dark bands of the `...D` maps, ground19) and which therefore reconverts - from
/// the PNG already on disk, with no new upscale.
pub fn entry_tool_is_current(key: &str, tool: &str) -> bool {
    tool == CONVERTER_TOOL
        || (tool == CONVERTER_TOOL_PREVIOUS
            && !key.strip_prefix("hd:").is_some_and(is_terrain_level_stem))
}

/// How much of a game folder's manifests were written by another tool version.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StaleReport {
    /// Entries in the manifests.
    pub entries: usize,
    /// Entries not stamped [`CONVERTER_TOOL`].
    pub stale: usize,
    /// A tool string met on a stale entry (the first one).
    pub example: String,
}

impl StaleReport {
    /// The warning to log, or `None` when everything is current.
    pub fn warning(&self) -> Option<String> {
        (self.stale > 0).then(|| {
            format!(
                "curated textures: {} of {} entries were converted by an older tool (`{}`, now `{}`); \
                 re-run `sfkit command call assets.convert` with SPELLFORCE_INSTALL set to refresh them",
                self.stale, self.entries, self.example, CONVERTER_TOOL
            )
        })
    }
}

/// Count the manifest entries of `<textures>/manifest.json` and `<textures_hd>/manifest.json`
/// whose `tool` differs from [`CONVERTER_TOOL`]. A missing or unreadable manifest counts nothing.
pub fn stale_report(dir: &GamedataDir) -> StaleReport {
    let mut report = StaleReport::default();
    for folder in [dir.textures_dir(), dir.textures_hd_dir()] {
        let Ok(text) = std::fs::read_to_string(folder.join("manifest.json")) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let Some(entries) = value.get("entries").and_then(|e| e.as_object()) else {
            continue;
        };
        for (key, entry) in entries {
            report.entries += 1;
            let tool = entry.get("tool").and_then(|t| t.as_str()).unwrap_or("");
            if !entry_tool_is_current(key, tool) {
                report.stale += 1;
                if report.example.is_empty() {
                    report.example = tool.to_string();
                }
            }
        }
    }
    report
}

/// The lookup stem of a texture name or path: file name, lower case, without extension.
pub fn texture_stem(name: &str) -> String {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let bare = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    bare.to_ascii_lowercase()
}

/// The stems that have a `.ktx2` in `dir`, read once so a lookup needs no file probe.
pub fn stems_in(dir: &std::path::Path) -> HashSet<String> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            name.strip_suffix(".ktx2").map(str::to_string)
        })
        .collect()
}

/// The stems that have a `.ktx2` under `folder/` in `sources` (the archive's names and the
/// loose folder's, unioned).
pub fn stems_in_sources(sources: &Sources, folder: &str) -> HashSet<String> {
    let prefix = format!("{folder}/");
    sources
        .names_under(&prefix)
        .into_iter()
        .filter_map(|name| {
            let file = name.strip_prefix(&prefix)?;
            // The families are flat: a name in a sub-folder is never a stem.
            if file.contains('/') {
                return None;
            }
            file.strip_suffix(".ktx2").map(str::to_string)
        })
        .collect()
}

impl GamedataDir {
    /// `<root>/textures` - the converted install textures.
    pub fn textures_dir(&self) -> PathBuf {
        self.root().join(TEXTURES_DIR)
    }

    /// The converted file of `stem`.
    pub fn converted_texture(&self, stem: &str) -> PathBuf {
        self.textures_dir().join(format!("{stem}.ktx2"))
    }

    /// The upscaled file of `stem`.
    pub fn hd_texture(&self, stem: &str) -> PathBuf {
        self.textures_hd_dir().join(format!("{stem}.ktx2"))
    }

    /// The converted texture's bytes for `stem` from the folder's sources.
    pub fn converted_texture_bytes(&self, sources: &Sources, stem: &str) -> Option<Vec<u8>> {
        sources.read(&format!("{TEXTURES_DIR}/{stem}.ktx2"))
    }

    /// The upscaled texture's bytes for `stem` from the folder's sources.
    pub fn hd_texture_bytes(&self, sources: &Sources, stem: &str) -> Option<Vec<u8>> {
        sources.read(&format!("{TEXTURES_HD_DIR}/{stem}.ktx2"))
    }

    /// The stems that have a `.ktx2` in `dir`, read once so a lookup needs no file probe.
    pub fn stems_in(dir: &std::path::Path) -> HashSet<String> {
        stems_in(dir)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn an_hd_terrain_level_of_the_previous_converter_is_stale_and_nothing_else_is() {
        assert!(entry_tool_is_current("hd:grass", CONVERTER_TOOL_PREVIOUS));
        assert!(entry_tool_is_current(
            "landscape_x_grass_l8",
            CONVERTER_TOOL_PREVIOUS
        ));
        assert!(!entry_tool_is_current(
            "hd:landscape_island_003_grassd_l8",
            CONVERTER_TOOL_PREVIOUS
        ));
        assert!(entry_tool_is_current(
            "hd:landscape_island_003_grassd_l8",
            CONVERTER_TOOL
        ));
        assert!(!entry_tool_is_current("hd:grass", "texfmt-2 x"));
        assert!(is_terrain_level_stem("landscape_island_003_grassd_l8.tga"));
        assert!(is_ground_stem("landscape_island_003_grassd_l8"));
        assert!(is_ground_stem("landscape_island_034_lavarockD"));
        assert!(!is_terrain_level_stem("landscape_island_034_lavarockd"));
        assert!(!is_ground_stem("landscape_island_worldd"));
        assert!(!is_ground_stem("landscape_ruin_greenland_column1"));
        assert!(!is_terrain_level_stem(
            "landscape_attachment_overhang_grass"
        ));
    }

    #[test]
    fn a_stem_drops_directory_and_extension() {
        assert_eq!(
            texture_stem("texture/Landscape_Grass_L0.DDS"),
            "landscape_grass_l0"
        );
        assert_eq!(texture_stem("a\\b\\leaf.tga"), "leaf");
        assert_eq!(texture_stem("plain"), "plain");
    }

    #[test]
    fn the_mask_rule_is_read_from_the_tool_string() {
        assert_eq!(mask_rule_of_tool(CONVERTER_TOOL), MASK_RULE);
        assert_eq!(mask_rule_of_tool(CONVERTER_TOOL_PREVIOUS), 0);
        assert_eq!(mask_rule_of_tool(""), 0);
        assert_eq!(mask_rule_of_tool("texfmt-9 something"), 0);
    }

    #[test]
    fn a_manifest_of_another_tool_version_is_reported_stale() {
        let root = std::env::temp_dir().join(format!("of-stale-{}", std::process::id()));
        let dir = GamedataDir::at(&root);
        std::fs::create_dir_all(dir.textures_hd_dir()).unwrap();
        let manifest = format!(
            r#"{{"version":1,"entries":{{"a":{{"tool":"texfmt-2 x"}},"b":{{"tool":"{CONVERTER_TOOL}"}}}}}}"#
        );
        std::fs::write(dir.textures_hd_dir().join("manifest.json"), manifest).unwrap();
        let report = stale_report(&dir);
        assert_eq!((report.entries, report.stale), (2, 1));
        assert_eq!(report.example, "texfmt-2 x");
        assert!(report.warning().unwrap().contains("assets.convert"));
        assert!(stale_report(&GamedataDir::at(root.join("none")))
            .warning()
            .is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_paths_sit_under_the_game_folder() {
        let dir = GamedataDir::at("/g");
        assert!(dir.converted_texture("x").ends_with("textures/x.ktx2"));
        assert!(dir.hd_texture("x").ends_with("textures_hd/x.ktx2"));
        assert!(GamedataDir::stems_in(&dir.textures_dir()).is_empty());
    }

    #[test]
    fn the_stems_of_a_source_set_are_its_flat_ktx2_names() {
        let root = std::env::temp_dir().join(format!("of-stems-{}", std::process::id()));
        let dir = GamedataDir::at(&root);
        std::fs::create_dir_all(dir.textures_hd_dir()).unwrap();
        std::fs::write(dir.hd_texture("grass"), b"x").unwrap();
        std::fs::write(dir.textures_hd_dir().join("notes.txt"), b"x").unwrap();
        let stems = stems_in_sources(&dir.sources(), TEXTURES_HD_DIR);
        assert!(stems.contains("grass"));
        assert_eq!(stems.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }
}

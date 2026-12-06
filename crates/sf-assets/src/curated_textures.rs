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

/// The source plan that collapsed every ground to its largest chart level: what a folder built
/// before [`SOURCE_PLAN`] states, and what a record written before the field existed reads as.
pub const SOURCE_PLAN_CHART_LEVELS: u32 = 1;

/// The source plan a folder of `hd` stems honestly is, given the grounds the install ships a
/// `.dds` for: [`SOURCE_PLAN`] when every such ground has its own `<ground>.ktx2`, else
/// [`SOURCE_PLAN_CHART_LEVELS`]. A record a placement or a combine writes states this, so its
/// stamp never claims a plan its stems do not have.
pub fn record_plan_of<'a>(hd: &HashSet<String>, dds: impl IntoIterator<Item = &'a str>) -> u32 {
    if grounds_from_levels_only(hd, dds).is_empty() {
        SOURCE_PLAN
    } else {
        SOURCE_PLAN_CHART_LEVELS
    }
}

/// The version of the **HD source plan**: which install file an HD copy is upscaled from, recorded
/// on the folder's own manifest (`source_plan`) so a folder built by an older plan can be told and
/// repaired without reading a single output.
///
/// `2` (round 29, ASSETS-02-7): a ground's copy is made from the ground's own
/// `texture/landscape_island_<n>_<kind>.dds` - the picture the near ground is drawn from
/// (MAP-01-22) - and a chart level (`texture/terrain/<ground>_l<N>.tga`) is only the stand-in for a
/// ground the install ships without a `.dds`. `1` (and a record written before the field existed,
/// which reads as 0): every ground collapsed to its largest chart level, a 64 px thumbnail whose
/// 4x upscale is a quarter of the `.dds`' detail.
pub const SOURCE_PLAN: u32 = 2;

/// The source plan a folder's record states: a record without the field - or no readable record -
/// is plan 0, "before the field", which is the old ground plan.
pub fn source_plan_of(manifest: &serde_json::Value) -> u32 {
    manifest
        .get("source_plan")
        .and_then(serde_json::Value::as_u64)
        .map_or(0, |plan| plan.min(u64::from(u32::MAX)) as u32)
}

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

/// The grounds whose HD copy was made from a **chart level** while the install also ships the
/// ground's own `.dds`: the shape of a `textures_hd` built by source plan 1 (ASSETS-02-7).
///
/// `hd`: the stems the HD folder serves. `dds`: the ground stems the install ships a
/// `texture/<stem>.dds` for. A stem the HD folder holds as `<stem>.ktx2` was made from the ground's
/// own picture and is current, so it is not returned; one it holds only as `<stem>_l<N>.ktx2` was
/// made from the chart thumbnail and is. A ground the install ships without a `.dds` is not
/// returned: a level is that ground's only picture, and its HD copy is right.
///
/// Empty for a folder built by the current plan (its grounds are all `<stem>.ktx2`), for a folder
/// with no grounds at all, and for the grounds the install ships as levels only. The setup asks it
/// to name the files a re-conversion writes; the game asks it once at start to say the folder is
/// old. `O(grounds)` beside the folder's listing, no file read.
pub fn grounds_from_levels_only<'a>(
    hd: &HashSet<String>,
    dds: impl IntoIterator<Item = &'a str>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for stem in dds {
        let stem = texture_stem(stem);
        if stem.is_empty() || hd.contains(&stem) {
            continue;
        }
        if !(1..=CHART_LEVELS).any(|level| hd.contains(&format!("{stem}_l{level}"))) {
            continue;
        }
        out.push(stem);
    }
    out.sort();
    out.dedup();
    out
}

/// The highest chart level the install ships per ground (`texture/terrain/<ground>_l<N>.tga`,
/// `N` up to 12; the shipped sets use `_l1`..`_l8`): the far chart's thumbnails, and the stand-in
/// source of a ground without a `.dds` (ASSETS-02-7).
pub const CHART_LEVELS: u32 = 12;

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
    fn a_ground_is_old_when_the_hd_folder_has_only_its_chart_level() {
        let set =
            |names: &[&str]| -> HashSet<String> { names.iter().map(|n| n.to_string()).collect() };
        let drives = [
            "landscape_island_005_grass",
            "landscape_island_008_rock",
            "landscape_island_011_moss",
        ];
        // The old plan's shape: every ground as its largest chart level, no `<ground>.ktx2`.
        let old = set(&[
            "landscape_island_005_grass_l8",
            "landscape_island_008_rock_l8",
            "sword_01",
        ]);
        let named = grounds_from_levels_only(&old, drives);
        assert_eq!(
            named,
            vec![
                "landscape_island_005_grass".to_string(),
                "landscape_island_008_rock".to_string()
            ]
        );
        // The current plan's shape: the ground's own `.dds` copy, and the level beside it.
        let current = set(&[
            "landscape_island_005_grass",
            "landscape_island_005_grass_l8",
            "landscape_island_008_rock",
            "landscape_island_011_moss",
        ]);
        assert!(grounds_from_levels_only(&current, drives).is_empty());
        // A ground the install ships as a level only (no `.dds`) is never named: its level is its
        // picture, and its HD copy is right. The caller passes only the grounds it has a `.dds`
        // for, so a level of a ground outside that list is nobody's business.
        let levels_only = set(&["landscape_island_011_moss_l8"]);
        assert!(grounds_from_levels_only(&levels_only, drives[..2].iter().copied()).is_empty());
        // The names a caller passes may be paths or file names with an extension.
        let named = grounds_from_levels_only(
            &set(&["landscape_island_005_grass_l8"]),
            ["texture/landscape_island_005_grass.dds"],
        );
        assert_eq!(named, vec!["landscape_island_005_grass".to_string()]);
        // An HD folder with no grounds at all: nothing to name.
        assert!(grounds_from_levels_only(&set(&["sword_01", "ui_sheet"]), drives).is_empty());
    }

    #[test]
    fn the_plan_field_reads_zero_when_the_record_has_none() {
        assert_eq!(
            source_plan_of(&serde_json::json!({"version": 1, "entries": {}})),
            0
        );
        assert_eq!(source_plan_of(&serde_json::json!({"source_plan": 2})), 2);
        assert_eq!(source_plan_of(&serde_json::json!({})), 0);
        // The numbers are the contract with a folder already on disk: plan 2 is the grounds' own
        // `.dds`, and 1 the chart-level collapse (a record without the field is 0, "before it").
        assert_eq!(SOURCE_PLAN, 2);
        assert_eq!(SOURCE_PLAN_CHART_LEVELS, 1);
    }

    #[test]
    fn a_record_states_the_plan_its_stems_have() {
        let set =
            |names: &[&str]| -> HashSet<String> { names.iter().map(|n| n.to_string()).collect() };
        let drives = ["landscape_island_005_grass"];
        // A ready-made set with the ground only as a chart level states the old plan.
        assert_eq!(
            record_plan_of(&set(&["landscape_island_005_grass_l8"]), drives),
            SOURCE_PLAN_CHART_LEVELS
        );
        // One with the ground's own copy states the current plan, and so does a set with no
        // grounds at all (a pack of props and UI sheets is not judged by a ground rule).
        assert_eq!(
            record_plan_of(
                &set(&[
                    "landscape_island_005_grass",
                    "landscape_island_005_grass_l8"
                ]),
                drives
            ),
            SOURCE_PLAN
        );
        assert_eq!(
            record_plan_of(&set(&["sword_01", "ui_sheet"]), drives),
            SOURCE_PLAN
        );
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

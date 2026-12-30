// SPDX-License-Identifier: GPL-3.0-or-later
//! The Project hub's content census (UX-22): what the mod's folder actually holds, per area.
//!
//! The hub answers "what does my mod contain?" with numbers a modder can check against the
//! folder: the maps it ships, the units it changes and places, the spell rows it edits, its
//! scripts, its quests, its pictures, sounds and models, its race rows, its effects, its
//! cutscenes and dialogs and its interface layouts. Nothing here decides a rule: the counts are
//! the files' own, read through the same readers the editors use ([`sf_map`] for a map,
//! [`sf_mod::TextOverlay`] for a `data/<chunk>.json` overlay, the effect patch scanner for an
//! `object/*.lua` effect, the script list's own naming rules for a cutscene and an NPC dialog).
//!
//! # Bounds
//!
//! A hostile or broken folder is counted, never walked without end: [`MAX_FILES`] files in all,
//! [`MAX_DEPTH`] folder levels, [`MAX_MAPS`] maps parsed for their placed units, [`MAX_MAP_BYTES`]
//! per map. A file that cannot be read is named in [`Census::notes`] and left out of its count;
//! it is never a panic and never a guess.

use std::path::{Path, PathBuf};

use crate::sections::Tab;
use crate::ui::icons::Icon;

/// The most files a census visits.
pub const MAX_FILES: usize = 20_000;
/// How deep the folder walk descends.
pub const MAX_DEPTH: usize = 3;
/// The most maps whose placed units are counted (each is parsed once).
pub const MAX_MAPS: usize = 64;
/// The largest map file the census reads, in bytes (the editor's own map limit is larger; a
/// census only counts what stands on a map).
pub const MAX_MAP_BYTES: u64 = 64 * 1024 * 1024;

/// The chunk ids the census reads overlays of.
const SPELLS: u16 = crate::catalog::kinds::SPELLS;
const SPELL_LINES: u16 = crate::catalog::kinds::SPELL_LINES;
const UNITS: u16 = crate::catalog::kinds::UNITS;
const RACES: u16 = crate::catalog::kinds::RACES;
const QUESTS: u16 = 2061;
/// The largest `object/*.lua` effect script the census reads, in bytes.
const MAX_EFFECT_SCRIPT: u64 = 4 * 1024 * 1024;

/// One area of the overview: its word, its count and where its editor lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    /// The stable key a scripted probe reads (`hub.maps`).
    pub key: &'static str,
    /// The hub's word for it.
    pub label: &'static str,
    pub count: usize,
    pub tab: Tab,
    pub icon: Icon,
    /// What the number means, in one line.
    pub hint: &'static str,
}

/// What the mod's folder holds, counted by area.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Census {
    /// `.map` files under the mod's `maps/`.
    pub maps: usize,
    /// Unit records placed on those maps plus the unit rows the mod's `data/2024.json` edits.
    pub units: usize,
    /// Spell rows in `data/2002.json` and spell lines in `data/2054.json`.
    pub spells: usize,
    /// `.lua` files under the mod's `script/`.
    pub scripts: usize,
    /// Top-level quests in `data/2061.json`.
    pub quests: usize,
    /// Pictures, sounds, models and videos under the mod's asset folders.
    pub assets: usize,
    /// Race rows in `data/2022.json` (the Factions editor's races).
    pub factions: usize,
    /// Effects the mod's `object/*.lua` files save (`EffectSave("name")`), each once.
    pub effects: usize,
    /// Cutscene scripts under the mod's `script/` (the game's naming, `n0_Cutscene<Name>.lua`).
    pub cutscenes: usize,
    /// NPC dialog scripts under the mod's `script/` (`n<NPC>.lua`, one per NPC).
    pub dialogs: usize,
    /// Interface layouts under the mod's `ui/layout/` (`<screen>.json`).
    pub layouts: usize,
    /// Every file the walk visited.
    pub files: usize,
    /// Files that could not be read or parsed, in the walk's order (bounded by [`MAX_FILES`]).
    pub notes: Vec<String>,
}

impl Census {
    /// Whether the census counted anything at all.
    pub fn is_empty(&self) -> bool {
        self.files == 0
    }

    /// The overview's rows, in the order the hub draws them.
    pub fn areas(&self) -> [Area; 11] {
        [
            Area {
                key: "maps",
                label: "Maps",
                count: self.maps,
                tab: Tab::Map,
                icon: Icon::Map,
                hint: "Maps this mod ships, under maps/",
            },
            Area {
                key: "units",
                label: "Units",
                count: self.units,
                tab: Tab::Data,
                icon: Icon::Database,
                hint: "Units placed on those maps and unit rows this mod changes",
            },
            Area {
                key: "spells",
                label: "Spells",
                count: self.spells,
                tab: Tab::Spells,
                icon: Icon::Spell,
                hint: "Spell rows and spell lines this mod changes",
            },
            Area {
                key: "scripts",
                label: "Scripts",
                count: self.scripts,
                tab: Tab::Scripts,
                icon: Icon::Scripts,
                hint: "Lua scripts under script/, the mod's own and its overrides",
            },
            Area {
                key: "quests",
                label: "Quests",
                count: self.quests,
                tab: Tab::Campaign,
                icon: Icon::Campaign,
                hint: "Quests this mod adds to a map's quest book",
            },
            Area {
                key: "assets",
                label: "Assets",
                count: self.assets,
                tab: Tab::Assets,
                icon: Icon::Image,
                hint: "Pictures, sounds, models and videos this mod ships",
            },
            Area {
                key: "factions",
                label: "Factions",
                count: self.factions,
                tab: Tab::Factions,
                icon: Icon::Faction,
                hint: "Race rows this mod changes, in the Factions editor",
            },
            Area {
                key: "effects",
                label: "Effects",
                count: self.effects,
                tab: Tab::Particles,
                icon: Icon::Sparkles,
                hint: "Effects the mod's object scripts define or change",
            },
            Area {
                key: "cutscenes",
                label: "Cutscenes",
                count: self.cutscenes,
                tab: Tab::Cinematics,
                icon: Icon::Cutscene,
                hint: "Cutscene scripts under script/, one file per scene",
            },
            Area {
                key: "dialogs",
                label: "Dialogs",
                count: self.dialogs,
                tab: Tab::Campaign,
                icon: Icon::Users,
                hint: "NPC dialog scripts under script/, one per NPC",
            },
            Area {
                key: "layouts",
                label: "Layouts",
                count: self.layouts,
                tab: Tab::Assets,
                icon: Icon::Grid,
                hint: "Interface layouts under ui/layout/, one file per screen",
            },
        ]
    }
}

/// Count what `dir` holds. `None` (a project without a folder yet) is an empty census.
pub fn read(dir: Option<&Path>) -> Census {
    let Some(dir) = dir else {
        return Census::default();
    };
    let mut census = Census::default();
    let mut visited = 0usize;

    // The maps: the first MAX_MAPS are read for their placed units and counted only when they
    // read and parse (a file that does not is named in the notes and left out); maps past the
    // read bound are counted by name, unread.
    let mut maps: Vec<PathBuf> = Vec::new();
    let mut unread = 0usize;
    walk(&dir.join("maps"), 0, &mut visited, &mut |path, name| {
        if has_extension(name, "map") {
            if maps.len() < MAX_MAPS {
                maps.push(path.to_path_buf());
            } else {
                unread = unread.saturating_add(1);
            }
        }
    });
    census.maps = unread;
    for map in &maps {
        match read_bounded(map, MAX_MAP_BYTES) {
            Ok(bytes) => match sf_map::MapDocument::parse(&bytes) {
                // `views.objects` is the unit placement family (chunk 0xC, MAP-01-P1): each
                // record is one figure standing on the map.
                Ok(doc) => {
                    census.maps = census.maps.saturating_add(1);
                    census.units = census.units.saturating_add(doc.views.objects.len());
                }
                Err(e) => census.notes.push(format!("{}: {e}", file_name(map))),
            },
            Err(e) => census.notes.push(format!("{}: {e}", file_name(map))),
        }
    }
    let mut dialog_npcs: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
    walk(&dir.join("script"), 0, &mut visited, &mut |_path, name| {
        if !has_extension(name, "lua") {
            return;
        }
        census.scripts = census.scripts.saturating_add(1);
        // The game names a cutscene script `n0_Cutscene<Name>.lua` and an NPC's dialog tree
        // `n<NPC>.lua` (`cinematic::parse::cutscene_named`, `campaign::scripts::npc_of_file`).
        if crate::cinematic::parse::cutscene_named(name) {
            census.cutscenes = census.cutscenes.saturating_add(1);
        }
        if let Some(npc) = crate::campaign::scripts::npc_of_file(name) {
            dialog_npcs.insert(npc);
        }
    });
    census.dialogs = dialog_npcs.len();
    for root in ["texture", "sound", "mesh", "skinning", "videos"] {
        walk(&dir.join(root), 0, &mut visited, &mut |_path, _name| {
            census.assets = census.assets.saturating_add(1);
        });
    }
    // The effects: every `object/*.lua` script's saved effect names, each once (`EffectSave`).
    let mut effect_names: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    walk(&dir.join("object"), 0, &mut visited, &mut |path, name| {
        if !has_extension(name, "lua") {
            return;
        }
        match read_bounded(path, MAX_EFFECT_SCRIPT)
            .and_then(|bytes| crate::particles::mod_effects::saved_names(&bytes))
        {
            Ok(names) => effect_names.extend(names),
            Err(e) => census.notes.push(format!("{}: {e}", file_name(path))),
        }
    });
    census.effects = effect_names.len();
    // The interface layouts the layout tool writes: `ui/layout/<screen>.json`.
    walk(
        &dir.join("ui").join("layout"),
        0,
        &mut visited,
        &mut |_path, name| {
            if has_extension(name, "json") {
                census.layouts = census.layouts.saturating_add(1);
            }
        },
    );
    // The overlays count as visited files too (their rows are read below).
    walk(&dir.join("data"), 0, &mut visited, &mut |_path, _name| {});

    // The data overlays: rows the editors write as `data/<chunk>.json`.
    let data = dir.join("data");
    census.spells = overlay_rows(&data, SPELLS, &mut census.notes).saturating_add(overlay_rows(
        &data,
        SPELL_LINES,
        &mut census.notes,
    ));
    census.units = census
        .units
        .saturating_add(overlay_rows(&data, UNITS, &mut census.notes));
    census.quests = quest_rows(&data, &mut census.notes);
    census.factions = overlay_rows(&data, RACES, &mut census.notes);
    census.files = visited;
    census
}

/// Visit every file under `dir`, bounded by [`MAX_DEPTH`] and [`MAX_FILES`]; `visited` counts
/// what the walk saw. Hidden names and symbolic links are not followed.
fn walk(dir: &Path, depth: usize, visited: &mut usize, on_file: &mut dyn FnMut(&Path, &str)) {
    if depth > MAX_DEPTH || *visited >= MAX_FILES || !dir.is_dir() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if *visited >= MAX_FILES {
            return;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            walk(&path, depth + 1, visited, on_file);
        } else if kind.is_file() {
            *visited = visited.saturating_add(1);
            on_file(&path, &name);
        }
    }
}

/// The number of rows one `data/<chunk>.json` sets: its rows and the rows of every row set.
fn overlay_rows(data: &Path, chunk: u16, notes: &mut Vec<String>) -> usize {
    let path = data.join(format!("{chunk}.json"));
    let Ok(bytes) = read_bounded(&path, 8 * 1024 * 1024) else {
        if path.is_file() {
            notes.push(format!("{}: cannot be read", file_name(&path)));
        }
        return 0;
    };
    match sf_mod::TextOverlay::parse(chunk, &bytes) {
        Ok(overlay) => {
            overlay.rows.len()
                + overlay
                    .row_sets
                    .iter()
                    .map(|set| set.rows.len())
                    .sum::<usize>()
        }
        Err(e) => {
            notes.push(format!("{}: {e}", file_name(&path)));
            0
        }
    }
}

/// The top-level quests `data/2061.json` adds (`ParentQuestID` 0 or absent).
fn quest_rows(data: &Path, notes: &mut Vec<String>) -> usize {
    let path = data.join(format!("{QUESTS}.json"));
    let Ok(bytes) = read_bounded(&path, 8 * 1024 * 1024) else {
        if path.is_file() {
            notes.push(format!("{}: cannot be read", file_name(&path)));
        }
        return 0;
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        notes.push(format!("{}: not JSON", file_name(&path)));
        return 0;
    };
    value
        .get("rows")
        .and_then(serde_json::Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter(|row| {
                    row.get("fields")
                        .and_then(|fields| fields.get("ParentQuestID"))
                        .and_then(serde_json::Value::as_i64)
                        .unwrap_or(0)
                        == 0
                })
                .count()
        })
        .unwrap_or(0)
}

/// Whether `name` ends in `.ext`, ignoring case.
fn has_extension(name: &str, ext: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

/// A path's last name, for a note.
fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Read a file no larger than `max` bytes.
fn read_bounded(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > max {
        return Err(format!(
            "{} bytes is larger than the {max}-byte limit",
            meta.len()
        ));
    }
    std::fs::read(path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openforce-hub-census-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn an_empty_folder_counts_nothing_and_never_panics() {
        let census = read(None);
        assert!(census.is_empty());
        let dir = scratch("empty");
        std::fs::create_dir_all(&dir).expect("dir");
        let census = read(Some(&dir));
        assert_eq!(census.maps, 0);
        assert_eq!(census.files, 0);
        assert!(census.notes.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn maps_scripts_assets_and_overlays_are_counted() {
        let dir = scratch("counts");
        std::fs::create_dir_all(dir.join("maps")).expect("maps");
        std::fs::create_dir_all(dir.join("script/p1")).expect("script");
        std::fs::create_dir_all(dir.join("texture")).expect("texture");
        std::fs::create_dir_all(dir.join("data")).expect("data");
        std::fs::write(
            dir.join("maps/one.map"),
            crate::hub::seed::sample_map(32, 3),
        )
        .expect("map");
        std::fs::write(dir.join("script/p1/n0.lua"), b"-- a script\n").expect("script");
        std::fs::write(dir.join("texture/pic.dds"), b"dd").expect("texture");
        std::fs::write(
            dir.join("data/2002.json"),
            r#"{"rows":[{"key":1,"fields":{"ManaUsage":15}},{"key":2,"fields":{"ManaUsage":9}}]}"#,
        )
        .expect("spells");
        std::fs::write(
            dir.join("data/2024.json"),
            r#"{"rows":[{"key":9,"fields":{"XP":10}}]}"#,
        )
        .expect("units");
        std::fs::write(
            dir.join("data/2061.json"),
            r#"{"rows":[{"key":1200,"fields":{"ParentQuestID":0}},{"key":1201,"fields":{"ParentQuestID":1200}}]}"#,
        )
        .expect("quests");

        let census = read(Some(&dir));
        assert_eq!(census.maps, 1);
        assert_eq!(census.scripts, 1);
        assert_eq!(census.assets, 1);
        assert_eq!(census.spells, 2);
        assert_eq!(census.units, 1 + 3, "the overlay row plus the three placed");
        assert_eq!(census.quests, 1, "the step is not a quest of its own");
        assert_eq!(
            census.files, 6,
            "one map, one script, one picture and three overlays"
        );
        assert!(census.notes.is_empty(), "{:?}", census.notes);

        let rows = census.areas();
        assert_eq!(
            rows.iter().map(|row| row.key).collect::<Vec<_>>(),
            [
                "maps",
                "units",
                "spells",
                "scripts",
                "quests",
                "assets",
                "factions",
                "effects",
                "cutscenes",
                "dialogs",
                "layouts"
            ]
        );
        assert_eq!(rows[0].count, 1);
        assert_eq!(rows[1].count, 4);
        assert_eq!(rows[2].count, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The rows the overview gained (EDAUD-26): a mod whose work is a faction, an effect, a
    /// cutscene, a dialog or a layout is counted on its own page instead of reading empty.
    #[test]
    fn factions_effects_cutscenes_dialogs_and_layouts_are_counted() {
        let dir = scratch("areas");
        std::fs::create_dir_all(dir.join("data")).expect("data");
        std::fs::create_dir_all(dir.join("object")).expect("object");
        std::fs::create_dir_all(dir.join("script/p1")).expect("script");
        std::fs::create_dir_all(dir.join("ui/layout")).expect("layout");
        std::fs::write(
            dir.join("data/2022.json"),
            r#"{"rows":[{"key":7,"fields":{"HearRange":10}},{"key":8,"fields":{"Morale":3}}]}"#,
        )
        .expect("races");
        // Two effects in one script, one shared with the second script: three names in all.
        std::fs::write(
            dir.join("object/Effects.lua"),
            b"-- mod effects\nEffectSave(\"Alpha\");\nEffectSave(\"Beta\")\n",
        )
        .expect("effects");
        std::fs::write(
            dir.join("object/More.lua"),
            b"EffectSave(\"Beta\")\nEffectSave(\"Gamma\")\n",
        )
        .expect("effects");
        std::fs::write(dir.join("script/p1/n0_CutsceneIntro.lua"), b"-- scene\n")
            .expect("cutscene");
        std::fs::write(dir.join("script/p1/n3260.lua"), b"-- npc dialog\n").expect("dialog");
        // The same NPC's file under another platform is one dialog, not two.
        std::fs::create_dir_all(dir.join("script/p2")).expect("script p2");
        std::fs::write(dir.join("script/p2/n3260.lua"), b"-- npc dialog\n").expect("dialog");
        std::fs::write(dir.join("script/p1/Quest.lua"), b"-- not a dialog\n").expect("script");
        std::fs::write(dir.join("ui/layout/hud.json"), b"{}").expect("layout");
        std::fs::write(dir.join("ui/layout/main-menu.json"), b"{}").expect("layout");

        let census = read(Some(&dir));
        assert_eq!(census.factions, 2, "the mod's race rows");
        assert_eq!(census.effects, 3, "Alpha, Beta, Gamma, each once");
        assert_eq!(census.cutscenes, 1);
        assert_eq!(census.dialogs, 1, "n3260 under two platforms is one NPC");
        assert_eq!(census.layouts, 2);
        assert_eq!(census.scripts, 4);
        let areas = census.areas();
        let count = |key: &str| {
            areas
                .iter()
                .find(|area| area.key == key)
                .map(|area| area.count)
        };
        assert_eq!(count("factions"), Some(2));
        assert_eq!(count("effects"), Some(3));
        assert_eq!(count("cutscenes"), Some(1));
        assert_eq!(count("dialogs"), Some(1));
        assert_eq!(count("layouts"), Some(2));
        // Each row has its editor to open.
        assert!(areas.iter().all(|area| area.hint.len() > 3));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// EDITOR-HUB.md: an unreadable file never adds to a count. A map that does not parse is
    /// named and left out of the maps row; a good one beside it is counted.
    #[test]
    fn a_map_that_does_not_read_is_named_and_not_counted() {
        let dir = scratch("broken-map");
        std::fs::create_dir_all(dir.join("maps")).expect("maps");
        std::fs::write(
            dir.join("maps/good.map"),
            crate::hub::seed::sample_map(32, 3),
        )
        .expect("good");
        std::fs::write(dir.join("maps/broken.map"), b"not a map").expect("broken");
        let census = read(Some(&dir));
        assert_eq!(census.maps, 1);
        assert!(
            census
                .notes
                .iter()
                .any(|note| note.starts_with("broken.map")),
            "{:?}",
            census.notes
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_overlay_is_a_note_not_a_panic() {
        let dir = scratch("broken");
        std::fs::create_dir_all(dir.join("data")).expect("data");
        std::fs::write(dir.join("data/2002.json"), b"not json").expect("broken");
        let census = read(Some(&dir));
        assert_eq!(census.spells, 0);
        assert!(census.notes.iter().any(|note| note.contains("2002.json")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The campaign's data rows, read once from `GameData.cff` and from the project's mod overlays.
//!
//! The tables (`docs/spec/CAMPAIGN-01.md` -03, `QUEST-01.md` -1):
//!
//! | chunk | name | row | what the editor reads |
//! |---|---|---|---|
//! | 2052 | `platforms` | 71 B: `PlatformID u32`, `Type u8`, `Filename Str64`, `StringID u16` | the map list, its order and the map path |
//! | 2053 | `portals` | 13 B: `PortalID u16`, `PlatformID u32`, `TargetX u16`, `TargetY u16`, `Flags u8`, `StringID u16` | a portal's destination and arrival cell |
//! | 2061 | `quests` | 17 B: `QuestID u32`, `ParentQuestID u32`, `bMainQuestFlag u8`, `TitleStringID u16`, `DetailStringID u16`, `SortOrder u32` | the quest tree and its two text ids |
//! | 2016 | `text` | 566 B: `ID u16`, `Language u8`, `Dialog u8`, `Tag Str50`, `String Str512` | a string by id, and a dialog line's text by its tag |
//!
//! The text table keeps **one row per language** for an id ("`ID` repeats"), which is why an edit
//! of it is a row set in [`crate::campaign::edit`] rather than a per-field row.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use sf_data::Database;

/// Table 2052 `platforms` (`CAMPAIGN-01-03`).
pub const PLATFORMS: u16 = 2052;
/// Table 2053 `portals` (`CAMPAIGN-01-03`).
pub const PORTALS: u16 = 2053;
/// Table 2061 `quests` (`QUEST-01-1`).
pub const QUESTS: u16 = 2061;
/// Table 2016 `text` (`DIALOG-01-15`, `QUEST-01-1`).
pub const TEXT: u16 = 2016;

/// The display language when none is chosen: **1**, the game's own. The text table's lowest
/// language is **0** (German), so "the table's first language" is not what the game shows: the
/// game's `text` lookup defaults to `LanguageID = 1` (`crates/sf-data/src/strings.rs`, the module
/// doc; `sf_ui::text::LANGUAGE_ENGLISH` is the same number), and the editor's table view starts on
/// 1 as well (`dbedit::model::DEFAULT_LANGUAGE`).
pub const DEFAULT_LANGUAGE: u8 = 1;

/// One row of table 2052: the campaign map's file, its kind and the name's text id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlatformRow {
    /// The path table 2052 gives, without `.map`: `Campaign\001_liannon`.
    pub file: String,
    /// `Type`: 0 = cut, 1 = used (`CAMPAIGN-01-03`).
    pub kind: u8,
    pub string_id: u16,
    /// The row's position in the table, which is the install's own order.
    pub order: usize,
}

/// One row of table 2053: where a portal id leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortalRow {
    pub platform: u32,
    pub x: u16,
    pub y: u16,
    /// `Flags`: the meaning is not established (`CAMPAIGN-01-03`).
    pub flags: u8,
    pub string_id: u16,
}

/// One quest's definition (table 2061): its parent step, its main-quest flag, its two texts and
/// the row's sort value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuestDef {
    pub parent: u32,
    pub main: bool,
    pub title: u16,
    pub detail: u16,
    /// `SortOrder`; the quest book does not use it (`QUEST-01-1`), the editor carries it verbatim.
    pub sort: u32,
}

/// One language's row of a text id (table 2016).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextRow {
    pub language: u8,
    /// The `Dialog` byte; the meaning is not established and it is carried into an edit verbatim.
    pub dialog: u8,
    /// The 50-byte handle; a dialog line's `Tag` is this field (`DIALOG-01-15`).
    pub tag: String,
    pub content: String,
}

/// The campaign's data, small enough to keep while the section is open.
#[derive(Clone, Debug, Default)]
pub struct CampaignData {
    pub install: PathBuf,
    /// The folder the map scripts are read from: `SPELLFORCE_LUA` when set, else the install's
    /// own `script/` when it carries the platforms, else the tree's `game_data/lua_sources`
    /// beside the install (the official Lua corpus; `crates/sf-script` resolves its corpus the
    /// same way). The install's own `script/` keeps only a handful of loose files - the
    /// platforms are in the paks or in `game_data/lua_sources`.
    pub lua_root: PathBuf,
    pub mod_dir: Option<PathBuf>,
    pub platforms: BTreeMap<u32, PlatformRow>,
    /// The platform ids in table 2052's row order (the install's own campaign order).
    pub platform_order: Vec<u32>,
    pub portals: BTreeMap<u16, PortalRow>,
    /// The portal ids in table order.
    pub portal_order: Vec<u16>,
    pub quests: BTreeMap<u32, QuestDef>,
    /// `TextID` -> its rows, one per language, lowest language first.
    pub texts: BTreeMap<u16, Vec<TextRow>>,
    /// `Tag` (lowercased) -> `TextID`; the first row wins, as the game's lookup does.
    pub tag_ids: HashMap<String, u16>,
    /// The campaign folders table 2052 names, in the order they first appear.
    pub campaigns: Vec<String>,
    pub notes: Vec<String>,
    /// The names of the units, items and objects (the catalogue the Map tab's palettes use), so
    /// the quest editor offers characters and items by name.
    pub catalog: std::sync::Arc<crate::catalog::Catalog>,
    /// The object and building footprints the game stamps into the walk grid (tables 2050,
    /// 2057, 2029, 2030; MAP-01-07): the map progression's gate check uses the game's grid.
    pub footprints: std::sync::Arc<sf_game::footprint::FootprintCatalog>,
    /// The portal rows the project's own overlay (data/2053.json) writes.
    pub mod_portals: std::collections::BTreeSet<u16>,
}

impl CampaignData {
    /// Load the install's `GameData.cff`, fold in the project's mod overlays and extract the four
    /// tables. The database is dropped before this returns.
    ///
    /// `mod_dir` is the project's mod folder; its `data/<chunk>.json` overlays are applied with
    /// `sf_mod::merge_text_overlays`, the same reader the game uses (`docs/MODS.md` §3a).
    pub fn load(install: &Path, mod_dir: Option<&Path>) -> Result<CampaignData, String> {
        let path = database_path(install)?;
        let base = Database::load(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let (database, notes) = apply_overlays(base, mod_dir)?;
        Ok(Self::from_database(database, install, mod_dir, notes))
    }

    /// Extract the four tables from a loaded (and already merged) database.
    pub fn from_database(
        database: Database,
        install: &Path,
        mod_dir: Option<&Path>,
        notes: Vec<String>,
    ) -> CampaignData {
        let mut data = CampaignData {
            install: install.to_path_buf(),
            lua_root: resolve_lua_root(install),
            mod_dir: mod_dir.map(Path::to_path_buf),
            notes,
            catalog: std::sync::Arc::new(crate::catalog::Catalog::from_database(&database)),
            footprints: std::sync::Arc::new(sf_game::footprint::FootprintCatalog::from_database(
                &database,
            )),
            mod_portals: mod_dir.map(own_portal_rows).unwrap_or_default(),
            ..CampaignData::default()
        };
        if let Some(table) = database.table(PLATFORMS) {
            // The file of a platform comes from the one rule (`crate::platform::map_files`: the
            // table's **last** row for the id wins); the row itself gives the order and the kind.
            let files = crate::platform::map_files(&database);
            for (order, row) in table.iter().enumerate() {
                let Some(id) = row.u32("PlatformID") else {
                    continue;
                };
                let Some(file) = files.get(&id).cloned() else {
                    continue;
                };
                let kind = row.u8("Type").unwrap_or(0);
                // A `Type` 0 row is a cut/unused platform (`CAMPAIGN-01-03`: "gestrichen"):
                // it is kept as a row (the table dump shows it) but it is not a campaign map.
                if kind != 0 {
                    let campaign = campaign_of(&file);
                    if !data.campaigns.contains(&campaign) {
                        data.campaigns.push(campaign);
                    }
                }
                data.platform_order.push(id);
                data.platforms.insert(
                    id,
                    PlatformRow {
                        file,
                        kind,
                        string_id: row.u16("StringID").unwrap_or(0),
                        order,
                    },
                );
            }
        }
        if let Some(table) = database.table(PORTALS) {
            for row in table.iter() {
                let Some(id) = row.u16("PortalID") else {
                    continue;
                };
                data.portal_order.push(id);
                data.portals.insert(
                    id,
                    PortalRow {
                        platform: row.u32("PlatformID").unwrap_or(0),
                        x: row.u16("TargetX").unwrap_or(0),
                        y: row.u16("TargetY").unwrap_or(0),
                        flags: row.u8("Flags").unwrap_or(0),
                        string_id: row.u16("StringID").unwrap_or(0),
                    },
                );
            }
        }
        if let Some(table) = database.table(QUESTS) {
            for row in table.iter() {
                let Some(id) = row.u32("QuestID") else {
                    continue;
                };
                data.quests.insert(
                    id,
                    QuestDef {
                        parent: row.u32("ParentQuestID").unwrap_or(0),
                        main: row.u8("bMainQuestFlag").unwrap_or(0) != 0,
                        title: row.u16("TitleStringID").unwrap_or(0),
                        detail: row.u16("DetailStringID").unwrap_or(0),
                        sort: row.u32("SortOrder").unwrap_or(0),
                    },
                );
            }
        }
        if let Some(table) = database.table(TEXT) {
            for row in table.iter() {
                let Some(id) = row.u16("ID") else {
                    continue;
                };
                let text = TextRow {
                    language: row.u8("Language").unwrap_or(DEFAULT_LANGUAGE),
                    dialog: row.u8("Dialog").unwrap_or(0),
                    tag: row.display_text("Tag").unwrap_or_default(),
                    content: row.display_text("String").unwrap_or_default(),
                };
                if !text.tag.is_empty() {
                    data.tag_ids
                        .entry(text.tag.to_ascii_lowercase())
                        .or_insert(id);
                }
                data.texts.entry(id).or_default().push(text);
            }
        }
        for rows in data.texts.values_mut() {
            rows.sort_by_key(|r| r.language);
        }
        data
    }

    /// The text of `id` in `language`, else in the lowest language the id carries.
    pub fn text(&self, id: u16, language: u8) -> Option<&str> {
        let rows = self.texts.get(&id)?;
        rows.iter()
            .find(|r| r.language == language)
            .or_else(|| rows.first())
            .map(|r| r.content.as_str())
    }

    /// The text id behind a dialog `Tag`, case-insensitively.
    pub fn tag_id(&self, tag: &str) -> Option<u16> {
        self.tag_ids.get(&tag.to_ascii_lowercase()).copied()
    }

    /// Whether `id` has no translation in `language`: the id has no row in that language, or its
    /// row is empty while another language of the id has text. An id empty in every language is
    /// not untranslated (nothing is missing), and neither is an id the table does not carry.
    pub fn untranslated(&self, id: u16, language: u8) -> bool {
        let Some(rows) = self.texts.get(&id) else {
            return false;
        };
        if rows.iter().all(|r| r.content.is_empty()) {
            return false;
        }
        match rows.iter().find(|r| r.language == language) {
            Some(row) => row.content.is_empty(),
            None => true,
        }
    }

    /// The text ids with at least one untranslated language, ascending (the "missing
    /// translations" filter).
    pub fn missing_translations(&self) -> Vec<u16> {
        let languages = self.languages();
        self.texts
            .keys()
            .copied()
            .filter(|id| languages.iter().any(|l| self.untranslated(*id, *l)))
            .collect()
    }

    /// A dialog line's text: the text table's row for the tag in `language` (`DIALOG-01-15`),
    /// else the script's own `String` the caller passes as `fallback`.
    pub fn tag_text(&self, tag: &str, language: u8, fallback: &str) -> String {
        self.tag_id(tag)
            .and_then(|id| self.text(id, language))
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| fallback.to_string())
    }

    /// The language the view starts on: the game's own ([`DEFAULT_LANGUAGE`]) when the text table
    /// carries it, else the lowest language the table has. The table's lowest row is German (0),
    /// which is *not* the game's pick; the selector still offers every language.
    pub fn display_language(&self) -> u8 {
        let languages = self.languages();
        if languages.contains(&DEFAULT_LANGUAGE) {
            DEFAULT_LANGUAGE
        } else {
            languages.first().copied().unwrap_or(DEFAULT_LANGUAGE)
        }
    }

    /// The languages the text table carries, ascending.
    pub fn languages(&self) -> Vec<u8> {
        let mut out: Vec<u8> = self
            .texts
            .values()
            .flat_map(|rows| rows.iter().map(|r| r.language))
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// A quest's title in `language`, else `quest <id>`.
    pub fn quest_title(&self, id: u32, language: u8) -> String {
        self.quests
            .get(&id)
            .and_then(|q| self.text(q.title, language))
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("quest {id}"))
    }

    /// A quest's detail text in `language` (empty when the table has none).
    pub fn quest_detail(&self, id: u32, language: u8) -> String {
        self.quests
            .get(&id)
            .and_then(|q| self.text(q.detail, language))
            .unwrap_or_default()
            .to_string()
    }

    /// A map's file path on disk: `<install>/map/<table 2052's filename>.map`, through the one
    /// "map of a platform" rule (`crate::platform`; the file kept here is that rule's last row).
    pub fn map_path(&self, platform: u32) -> Option<PathBuf> {
        let file = &self.platforms.get(&platform)?.file;
        // A map the mod ships (`map/<folder>/<stem>.map` in the mod folder) shadows the install's,
        // and is the only copy of a map the mod adds to the chain.
        if let Some(mod_dir) = &self.mod_dir {
            if let Some(own) = crate::platform::find_map_under(mod_dir, file) {
                return Some(own);
            }
        }
        if let Some(under) = crate::platform::find_map_under(&self.install, file) {
            return Some(under);
        }
        // The install may keep the map only in `map.ofpak` or in the corpus: read it by name.
        let under = crate::platform::map_path_under(&self.install, file);
        Some(crate::platform::resolve_map_file(&under, &self.install).unwrap_or(under))
    }

    /// The platform's script folder, `<lua root>/script/p<platform>` (`CAMPAIGN-MAPS` §1). Some
    /// installs spell it `P<platform>`; the folder is found by a case-insensitive match (Windows
    /// answers that anyway, a case-sensitive file system does not).
    pub fn script_dir(&self, platform: u32) -> PathBuf {
        let wanted = format!("script/p{platform}");
        sf_io::casefs::resolve(&self.lua_root, &wanted)
            .unwrap_or_else(|| self.lua_root.join("script").join(format!("p{platform}")))
    }

    /// The project's overlay copy of a script folder, when the project names a mod folder.
    pub fn mod_script_dir(&self, platform: u32) -> Option<PathBuf> {
        let mod_dir = self.mod_dir.as_ref()?;
        let dir = sf_io::casefs::resolve(mod_dir, &format!("script/p{platform}"))
            .unwrap_or_else(|| mod_dir.join("script").join(format!("p{platform}")));
        dir.is_dir().then_some(dir)
    }

    /// A short name for a platform: table 2052's file's last component without its file-number
    /// prefix (`Campaign\001_liannon` -> `Liannon`, `Campaign\008NP_stoneblade_mountain` ->
    /// `Stoneblade Mountain`). The name comes from the file stem: table 2052's `StringID` is quest
    /// text or `<No String ID>` in this install, never the map name (`CAMPAIGN-01-03`), so the
    /// prefix is the install's file numbering and not part of the name.
    pub fn map_title(&self, platform: u32) -> String {
        let Some(row) = self.platforms.get(&platform) else {
            return format!("platform {platform}");
        };
        let stem = row.file.rsplit(['\\', '/']).next().unwrap_or(&row.file);
        let stem = stem.strip_suffix(".map").unwrap_or(stem);
        let stem = map_name_of_file(stem);
        let mut out = String::new();
        for part in stem.split('_') {
            if !out.is_empty() {
                out.push(' ');
            }
            let mut chars = part.chars();
            if let Some(first) = chars.next() {
                out.extend(first.to_uppercase());
                out.push_str(chars.as_str());
            }
        }
        if out.is_empty() {
            format!("platform {platform}")
        } else {
            out
        }
    }

    /// The campaign's tutorial map, when table 2052 carries one: a `Type` 0 row whose file stem is
    /// `tutorial` inside the campaign's folder (`Campaign\tutorial`).
    ///
    /// The tutorial is the one playable `Type` 0 row (`PLAY-01-06`, `CAMPAIGN-MAPS` §1): the engine
    /// starts `map\campaign\tutorial.map` for slot 0 (`0x00B9090C` is the literal `TUTORIAL`), and
    /// no `Campaign2`/`Campaign3` tutorial ships. The mark is the file name, not a table flag, and
    /// `Type` 0 is what keeps it out of the chain.
    pub fn tutorial_platform(&self, campaign: &str) -> Option<u32> {
        self.platform_order.iter().copied().find(|id| {
            self.platforms.get(id).is_some_and(|row| {
                row.kind == 0
                    && campaign_of(&row.file).eq_ignore_ascii_case(campaign)
                    && is_tutorial_file(&row.file)
            })
        })
    }

    /// Whether the project's own overlay writes portal row `id`.
    pub fn mod_overlay_portal(&self, id: u16) -> bool {
        self.mod_portals.contains(&id)
    }

    /// The platforms table 2052 puts in `campaign` (its file's first folder), in row order. A
    /// `Type` 0 row is a cut platform and not a map of the campaign (`CAMPAIGN-01-03`).
    pub fn platforms_in(&self, campaign: &str) -> Vec<u32> {
        self.platform_order
            .iter()
            .copied()
            .filter(|id| {
                self.platforms.get(id).is_some_and(|row| {
                    row.kind != 0 && campaign_of(&row.file).eq_ignore_ascii_case(campaign)
                })
            })
            .collect()
    }
}

/// The campaign folder a map path names: the first component (`Campaign`, `Campaign2`,
/// `Campaign3`), or `other` when the path has one component.
pub fn campaign_of(file: &str) -> String {
    match file.split(['\\', '/']).next() {
        Some(first) if file.contains('\\') || file.contains('/') => first.to_string(),
        _ => "other".to_string(),
    }
}

/// The file's last component without `.map` and without the install's file-number prefix.
///
/// The prefix is digits with optional trailing capitals (`000_`, `P101_`, `008NP_`); it is file
/// numbering, not a name. A prefix that carries other characters (a campaign's own folder or a
/// free-game name like `Coop_`) is kept.
fn map_name_of_file(stem: &str) -> &str {
    let Some((prefix, rest)) = stem.split_once('_') else {
        return stem;
    };
    let numbered = !prefix.is_empty()
        && prefix.chars().any(|c| c.is_ascii_digit())
        && prefix
            .chars()
            .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase());
    if numbered && !rest.is_empty() {
        rest
    } else {
        stem
    }
}

/// Whether a map path is the tutorial's file (`Campaign\tutorial`, `tutorial.map`).
pub fn is_tutorial_file(file: &str) -> bool {
    let stem = file.rsplit(['\\', '/']).next().unwrap_or(file);
    let stem = stem.strip_suffix(".map").unwrap_or(stem);
    stem.eq_ignore_ascii_case("tutorial")
}

/// `<install>/data/GameData.cff`, or the shard layout `<install>/shard0/data/GameData.cff`
/// (`dbedit::model::TableDoc::load_install` tries the same two).
fn database_path(install: &Path) -> Result<PathBuf, String> {
    let candidates = [
        install.join("shard0").join("data").join("GameData.cff"),
        install.join("data").join("GameData.cff"),
    ];
    candidates
        .iter()
        .find(|p| p.is_file())
        .cloned()
        .ok_or_else(|| format!("no GameData.cff under {}", install.display()))
}

/// Where the map scripts are read from.
///
/// 1. `SPELLFORCE_LUA`, when it points at a folder with `script/`;
/// 2. `<install>/modding/Original Scripts` - the install's official Lua text, which the setup
///    copies from the modding kit (a retail install ships its scripts compiled inside `pak/`;
///    a packed install keeps them in `base.ofpak`, so the official tree is the readable copy);
/// 3. the install itself, when its `script/` carries a platform folder;
/// 4. `game_data/lua_sources` beside the install (the official Lua corpus, the same tree
///    `crates/sf-script` resolves; the install's own `script/` has only a handful of loose files);
/// 5. the install, so the failure names the folder the user typed.
fn resolve_lua_root(install: &Path) -> PathBuf {
    let has_script = |root: &Path| root.join("script").is_dir();
    if let Some(env) = std::env::var_os("SPELLFORCE_LUA").filter(|v| !v.is_empty()) {
        let root = PathBuf::from(env);
        if has_script(&root) {
            return root;
        }
    }
    if let Some(root) = crate::install::lua_text_root(install) {
        return root;
    }
    if install.join("script").join("p1").is_dir() || install.join("script").join("P63").is_dir() {
        return install.to_path_buf();
    }
    if let Some(parent) = install.parent() {
        let corpus = parent.join("lua_sources");
        if has_script(&corpus) {
            return corpus;
        }
    }
    install.to_path_buf()
}

/// The keys of the project's `data/2053.json` (its own portal rows).
fn own_portal_rows(dir: &Path) -> std::collections::BTreeSet<u16> {
    let path = dir
        .join(sf_mod::OVERLAY_DIR)
        .join(sf_mod::TextOverlay::file_name(PORTALS));
    let Some(bytes) = crate::staged::read(&path) else {
        return std::collections::BTreeSet::new();
    };
    crate::dbedit::overlay::import_overlay(PORTALS, &bytes)
        .map(|edits| {
            edits
                .rows
                .keys()
                .chain(edits.row_sets.keys())
                .filter_map(|(_, key)| u16::try_from(*key).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Fold the project's `data/<chunk>.json` overlays into the database. A file that does not parse
/// is reported and skipped, never fatal: a modder's hand edit must not stop the view. A list the
/// merge itself refuses is an error, because the game's loader refuses the same list
/// (`docs/MODS.md` §3a).
pub(crate) fn apply_overlays(
    base: Database,
    mod_dir: Option<&Path>,
) -> Result<(Database, Vec<String>), String> {
    let mut notes = Vec::new();
    let Some(dir) = mod_dir else {
        return Ok((base, notes));
    };
    let mut overlays = Vec::new();
    for chunk in [PLATFORMS, PORTALS, QUESTS, TEXT] {
        let path = dir
            .join(sf_mod::OVERLAY_DIR)
            .join(sf_mod::TextOverlay::file_name(chunk));
        let Some(bytes) = crate::staged::read(&path) else {
            continue;
        };
        match sf_mod::TextOverlay::parse(chunk, &bytes) {
            Ok(overlay) => overlays.push(overlay),
            Err(e) => notes.push(format!("{}: {e}", path.display())),
        }
    }
    if overlays.is_empty() {
        return Ok((base, notes));
    }
    let mods = [sf_mod::ModOverlay {
        mod_id: "project".to_string(),
        overlays,
    }];
    match sf_mod::merge_text_overlays(base, &mods) {
        Ok(report) => Ok((report.database, notes)),
        Err(e) => Err(format!("the project's overlays did not merge: {e}")),
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use crate::dbedit::model::testutil::cff;

    /// A 71-byte `platforms` row.
    fn platform(id: u32, kind: u8, file: &str, string_id: u16) -> Vec<u8> {
        let mut r = vec![0u8; 71];
        r[0..4].copy_from_slice(&id.to_le_bytes());
        r[4] = kind;
        let bytes = file.as_bytes();
        let n = bytes.len().min(63);
        r[5..5 + n].copy_from_slice(&bytes[..n]);
        r[69..71].copy_from_slice(&string_id.to_le_bytes());
        r
    }

    /// A 13-byte `portals` row.
    fn portal(id: u16, platform: u32, x: u16, y: u16, flags: u8) -> Vec<u8> {
        let mut r = vec![0u8; 13];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[2..6].copy_from_slice(&platform.to_le_bytes());
        r[6..8].copy_from_slice(&x.to_le_bytes());
        r[8..10].copy_from_slice(&y.to_le_bytes());
        r[10] = flags;
        r
    }

    /// A 17-byte `quests` row.
    fn quest(id: u32, parent: u32, main: u8, title: u16, detail: u16) -> Vec<u8> {
        let mut r = vec![0u8; 17];
        r[0..4].copy_from_slice(&id.to_le_bytes());
        r[4..8].copy_from_slice(&parent.to_le_bytes());
        r[8] = main;
        r[9..11].copy_from_slice(&title.to_le_bytes());
        r[11..13].copy_from_slice(&detail.to_le_bytes());
        r[13..17].copy_from_slice(&id.to_le_bytes());
        r
    }

    /// A 566-byte `text` row.
    fn text(id: u16, language: u8, tag: &str, content: &str) -> Vec<u8> {
        let mut r = vec![0u8; 566];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[2] = language;
        let tag = tag.as_bytes();
        let n = tag.len().min(49);
        r[4..4 + n].copy_from_slice(&tag[..n]);
        let content = content.as_bytes();
        let n = content.len().min(511);
        r[54..54 + n].copy_from_slice(&content[..n]);
        r
    }

    fn fixture() -> CampaignData {
        let database = Database::parse(&cff(&[
            (
                PLATFORMS,
                1,
                [
                    platform(1, 1, "Campaign\\001_liannon", 11),
                    platform(2, 1, "Campaign\\002_eloni", 12),
                    platform(11, 1, "Campaign\\008NP_stoneblade_mountain", 14),
                    platform(78, 0, "Campaign\\tutorial", 15),
                    platform(101, 1, "Campaign2\\P101_Mirraw_Thur", 13),
                ]
                .concat(),
            ),
            (
                PORTALS,
                1,
                [portal(1117, 1, 114, 23, 1), portal(1141, 2, 91, 142, 0)].concat(),
            ),
            (
                QUESTS,
                1,
                [quest(424, 0, 1, 100, 101), quest(425, 424, 0, 102, 103)].concat(),
            ),
            (
                TEXT,
                1,
                [
                    text(100, 1, "quest424", "To Greyfell"),
                    text(100, 2, "quest424", "Nach Graufurt"),
                    text(101, 1, "", "Follow the path"),
                    text(200, 1, "captain001", "Aonirs light"),
                    text(200, 2, "captain001", "Aonirs Licht"),
                ]
                .concat(),
            ),
        ]))
        .expect("the fixture parses");
        CampaignData::from_database(database, Path::new("C:\\install"), None, Vec::new())
    }

    #[test]
    fn the_four_tables_are_read_in_table_order() {
        let data = fixture();
        assert_eq!(data.platform_order, vec![1, 2, 11, 78, 101]);
        assert_eq!(data.portal_order, vec![1117, 1141]);
        assert_eq!(
            data.platforms.get(&2).map(|r| r.file.as_str()),
            Some("Campaign\\002_eloni")
        );
        assert_eq!(
            data.portals.get(&1117).copied(),
            Some(PortalRow {
                platform: 1,
                x: 114,
                y: 23,
                flags: 1,
                string_id: 0
            })
        );
        assert_eq!(data.campaigns, vec!["Campaign", "Campaign2"]);
    }

    #[test]
    fn a_quest_carries_its_parent_and_its_text_in_each_language() {
        let data = fixture();
        assert_eq!(
            data.quests.get(&425).copied(),
            Some(QuestDef {
                parent: 424,
                main: false,
                title: 102,
                detail: 103,
                sort: 425
            })
        );
        assert_eq!(data.quest_title(424, 1), "To Greyfell");
        assert_eq!(data.quest_title(424, 2), "Nach Graufurt");
        // A language the row does not carry falls back to the lowest one it has.
        assert_eq!(data.quest_title(424, 4), "To Greyfell");
        assert_eq!(data.quest_detail(425, 1), "");
        assert_eq!(data.quest_title(9999, 1), "quest 9999");
    }

    #[test]
    fn a_dialog_line_is_found_by_its_tag_in_the_shown_language() {
        let data = fixture();
        assert_eq!(data.tag_id("captain001"), Some(200));
        assert_eq!(data.tag_text("CAPTAIN001", 1, "script"), "Aonirs light");
        assert_eq!(data.tag_text("captain001", 2, "script"), "Aonirs Licht");
        // A tag the table does not carry keeps the script's own string (the German fallback).
        assert_eq!(data.tag_text("nope", 1, "script text"), "script text");
        assert_eq!(data.languages(), vec![1, 2]);
        assert_eq!(data.text(200, 1), Some("Aonirs light"));
    }

    #[test]
    fn a_text_row_with_empty_other_languages_is_untranslated_and_listed() {
        let mut data = fixture();
        // A new id written in language 1 only: its language 2 row is empty, as a new row is.
        let row = |language: u8, content: &str| TextRow {
            language,
            dialog: 0,
            tag: String::new(),
            content: content.to_string(),
        };
        data.texts.insert(900, vec![row(1, "Hello"), row(2, "")]);
        // An id empty in every language is not missing anything.
        data.texts.insert(901, vec![row(1, ""), row(2, "")]);

        assert!(!data.untranslated(900, 1));
        assert!(data.untranslated(900, 2));
        // A language the id has no row for at all is untranslated as well.
        assert!(data.untranslated(900, 9));
        assert!(!data.untranslated(901, 1));
        // The fixture's translated text is not flagged, and an unknown id is not untranslated.
        assert!(!data.untranslated(200, 1));
        assert!(!data.untranslated(200, 2));
        assert!(!data.untranslated(9999, 1));

        let missing = data.missing_translations();
        assert!(missing.contains(&900));
        assert!(!missing.contains(&901));
        assert!(!missing.contains(&200));
        assert!(missing.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn a_platforms_map_path_and_title_follow_table_2052() {
        let data = fixture();
        assert_eq!(data.map_title(1), "Liannon");
        assert_eq!(data.map_title(101), "Mirraw Thur");
        assert_eq!(data.map_title(9999), "platform 9999");
        let path = data.map_path(2).expect("platform 2 has a file");
        assert!(
            path.ends_with("map/Campaign/002_eloni.map"),
            "{}",
            path.display()
        );
        assert!(data.script_dir(63).ends_with("script/p63"));
    }

    #[test]
    fn a_campaigns_platforms_are_its_own_folder_in_row_order() {
        let data = fixture();
        assert_eq!(data.platforms_in("Campaign"), vec![1, 2, 11]);
        assert_eq!(data.platforms_in("campaign2"), vec![101]);
        assert_eq!(campaign_of("Campaign\\001_liannon"), "Campaign");
        assert_eq!(campaign_of("single_folder"), "other");
    }

    #[test]
    fn the_file_number_prefix_is_not_part_of_a_maps_name() {
        let data = fixture();
        // The install numbers its campaign files, sometimes with capitals after the digits.
        assert_eq!(data.map_title(11), "Stoneblade Mountain");
        assert!(is_tutorial_file("Campaign\\tutorial"));
        assert!(is_tutorial_file("Tutorial.map"));
        assert!(!is_tutorial_file("Campaign\\018_farlorns_hope"));
        // A name whose first part is not a file number keeps it.
        assert_eq!(map_name_of_file("Coop_01_rpg"), "Coop_01_rpg");
        assert_eq!(map_name_of_file("SotP-The_Barrens"), "SotP-The_Barrens");
    }

    #[test]
    fn the_tutorial_is_the_type_zero_tutorial_file_of_its_campaign() {
        let data = fixture();
        assert_eq!(data.tutorial_platform("Campaign"), Some(78));
        assert_eq!(data.tutorial_platform("Campaign2"), None);
        assert!(!data.platforms_in("Campaign").contains(&78));
        assert_eq!(data.map_title(78), "Tutorial");
    }

    #[test]
    fn the_view_starts_on_the_games_language_not_the_tables_lowest() {
        let data = fixture();
        // The fixture's text rows are languages 1 and 2; 1 is the game's pick.
        assert_eq!(data.display_language(), 1);
        // A table without language 1 falls back to the lowest language it carries.
        let database = Database::parse(&cff(&[(TEXT, 1, text(100, 3, "quest424", "Nur drei"))]))
            .expect("the fixture parses");
        let german_only =
            CampaignData::from_database(database, Path::new("C:\\install"), None, Vec::new());
        assert_eq!(german_only.languages(), vec![3]);
        assert_eq!(german_only.display_language(), 3);
    }

    #[test]
    fn the_corpus_tables_match_the_spec_counts() {
        // CAMPAIGN-01-E: table 2053 has 195 rows, table 2052 has 104; QUEST-01-1: 1040 quests.
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let data = CampaignData::load(Path::new(&install), None).expect("the install loads");
        assert_eq!(data.platforms.len(), 104);
        assert_eq!(data.portals.len(), 195);
        assert_eq!(data.quests.len(), 1040);
        let target = data.portals.get(&1117).expect("portal 1117");
        assert_eq!((target.platform, target.x, target.y), (1, 114, 23));
        assert_eq!(
            data.portals.get(&1048).map(|p| (p.platform, p.x, p.y)),
            Some((63, 470, 338))
        );
        assert_eq!(data.map_title(1), "Liannon");
        assert_eq!(data.map_title(63), "Greyfell");
        assert_eq!(data.map_title(207), "Raven Pass");
        // The file numbering is not part of the name: `Campaign\008NP_stoneblade_mountain`.
        assert_eq!(data.map_title(11), "Stoneblade Mountain");
        assert_eq!(data.map_title(78), "Tutorial");
        // A Greyfell dialog tag is in the text table (DIALOG-01-15).
        assert!(data.tag_id("captain001").is_some());
        // The text table's lowest language is German (0); the game's own pick is 1, which is what
        // the view starts on (`sf-data`'s `text` default, `sf_ui::text::LANGUAGE_ENGLISH`).
        assert_eq!(data.languages().first().copied(), Some(0));
        assert!(data.languages().contains(&1));
        assert_eq!(data.display_language(), 1);
        // The used maps per campaign (`CAMPAIGN-MAPS` §1's rows); the install's `Type` 0 rows are
        // cut platforms and are not maps. It marks the tutorial (78) `Type` 0 although the map is
        // playable (PLAY-01-06), so the tutorial is not in the chain.
        assert_eq!(data.platforms_in("Campaign").len(), 21);
        assert_eq!(data.platforms_in("Campaign2").len(), 12);
        assert_eq!(data.platforms_in("Campaign3").len(), 14);
        assert_eq!(data.platforms.get(&78).map(|row| row.kind), Some(0));
        // The tutorial is its own start slot: the `Type` 0 row named `tutorial` in Campaign's
        // folder. No expansion ships one.
        assert_eq!(data.tutorial_platform("Campaign"), Some(78));
        assert_eq!(data.tutorial_platform("Campaign2"), None);
        assert_eq!(data.tutorial_platform("Campaign3"), None);
        // The scripts come from the Lua corpus beside the install when the install's own
        // `script/` carries no platform folder.
        assert!(
            data.script_dir(1).is_dir(),
            "{}",
            data.script_dir(1).display()
        );
        assert!(
            data.script_dir(63).is_dir(),
            "{}",
            data.script_dir(63).display()
        );
        assert!(data
            .lua_root
            .join("script")
            .join("GdsQuestRewards.lua")
            .is_file());
    }

    #[test]
    fn a_map_the_mod_ships_is_the_one_the_chain_reads() {
        let dir = std::env::temp_dir().join(format!("sf-campaign-modmap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut data = CampaignData {
            install: dir.join("install"),
            mod_dir: Some(dir.join("mod")),
            ..Default::default()
        };
        data.platforms.insert(
            901,
            PlatformRow {
                file: "Own\\first".to_string(),
                kind: 1,
                string_id: 0,
                order: 0,
            },
        );
        // Not in the mod yet: the install's path (which does not exist here either).
        assert_eq!(
            data.map_path(901),
            Some(
                dir.join("install")
                    .join("map")
                    .join("Own")
                    .join("first.map")
            )
        );
        let own = dir.join("mod").join("map").join("Own").join("first.map");
        std::fs::create_dir_all(own.parent().expect("dir")).expect("dir");
        std::fs::write(&own, b"x").expect("write");
        assert_eq!(data.map_path(901), Some(own));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

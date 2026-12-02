// SPDX-License-Identifier: GPL-3.0-or-later
//! The one "map of a platform" rule: which map file a table-2052 row names, and where it sits.
//!
//! A campaign platform is a row of `GameData.cff`'s `platforms` table (chunk 2052,
//! CAMPAIGN-01-03): `PlatformID`, `Type`, `Filename` (64 bytes, a path without `.map`) and
//! `StringID`. **Table 2052 spells more than one row for some platforms**, and the map the game
//! loads is the one of the **last** row (documented at CUTSCENE-01-21 under "The map"; the
//! install's own `map/` tree carries the used-up rows too, so taking the first opens another
//! map — Greyfell would open Leafshade).
//!
//! That rule existed twice, once in `cinematic::player::resolve_map_for_platform` and once in
//! `campaign::data` (the platform map kept by its row order). It lives here now: [`map_files`]
//! is the rule for a whole table, [`map_file`] for one platform, [`map_relative`] and
//! [`map_path_under`] turn the stored `Campaign\000_Greyfell` into a path, and [`locate`] looks
//! the file up under the install and the unpacked corpus.
//!
//! Nothing here reads a map: it answers which file a platform names and where that file is.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sf_data::Database;

/// `platforms` (chunk 2052, `CAMPAIGN-01-03`).
pub const PLATFORMS: u16 = 2052;

/// Every platform's map file of one database: `PlatformID` -> `Filename`, with the **last** row
/// winning (the rule in the module docs). A row without an id or without a file names no map
/// and is skipped, as a platform the table only deletes (`Type` 0) still does name its file.
pub fn map_files(database: &Database) -> BTreeMap<u32, String> {
    let mut files = BTreeMap::new();
    let Some(table) = database.table(PLATFORMS) else {
        return files;
    };
    for row in table.iter() {
        let Some(platform) = row.u32("PlatformID") else {
            continue;
        };
        let Some(file) = row
            .string_display("Filename")
            .filter(|file| !file.is_empty())
        else {
            continue;
        };
        // Inserting again is the rule: a later row for the same platform replaces the earlier
        // one, so the map kept for the id is the table's last.
        files.insert(platform, file);
    }
    files
}

/// The map file one platform names (`None` when the table has no row for it).
pub fn map_file(database: &Database, platform: u32) -> Option<String> {
    map_files(database).remove(&platform)
}

/// Table 2052's stored file as a relative map path: `Campaign\000_Greyfell` becomes the
/// platform's own components with `.map` (the extension the table leaves off).
pub fn map_relative(file: &str) -> PathBuf {
    let mut path = PathBuf::new();
    for part in file.split(['\\', '/']).filter(|part| !part.is_empty()) {
        path.push(part);
    }
    path.with_extension("map")
}

/// The map file of a platform under one root: `<root>/map/<relative>`.
pub fn map_path_under(root: &Path, file: &str) -> PathBuf {
    root.join("map").join(map_relative(file))
}

/// The map file of a platform under one root when it exists, matched ignoring case: table 2052
/// spells `Campaign\000_Greyfell` and the unpacked tree keeps `map/campaign/000_Greyfell.map`,
/// which only a case-insensitive file system answers for the literal path.
pub fn find_map_under(root: &Path, file: &str) -> Option<PathBuf> {
    let relative = map_relative(file).to_string_lossy().replace('\\', "/");
    sf_io::casefs::resolve(root, &format!("map/{relative}")).filter(|path| path.is_file())
}

/// The roots a platform's map is searched under, in order: the install, the unpacked corpus
/// (`SPELLFORCE_CORPUS`) and the corpus beside the install (`<install>/../unpacked`).
/// Duplicates are dropped, an empty install yields the corpus roots alone.
pub fn search_roots(install: &Path) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if !install.as_os_str().is_empty() {
        // The setup's `resources\map\` first: it is a loose copy of the original maps and is
        // there even when a packed install has no `map\` folder left (`install::map_resources_root`).
        if let Some(resources) = crate::install::map_resources_root(install) {
            roots.push(resources);
        }
        roots.push(install.to_path_buf());
    }
    if let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS").filter(|value| !value.is_empty()) {
        roots.push(PathBuf::from(corpus));
    }
    if let Some(parent) = install.parent() {
        roots.push(parent.join("unpacked"));
    }
    roots.dedup();
    roots
}

/// The roots a map is read from by name: [`search_roots`], then the setup's game folder (its
/// `map.ofpak`) when that is not one of them.
pub fn map_source_roots(install: &Path) -> Vec<PathBuf> {
    let mut roots = search_roots(install);
    if let Some(gamedata) = sf_assets::GamedataDir::resolve() {
        let root = gamedata.root().to_path_buf();
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    roots
}

/// A readable file for `path`: `path` itself when it is a file; else, when `path` lies under
/// `<root>/map/` of one of the [`map_source_roots`] (or is already `map/...`), the map by name from
/// the first source that holds it - a loose file, or a `map.ofpak` entry unpacked once into the
/// cache (`sf_mod::MapSources`). The cached copy is only ever read: a save goes to the project
/// (`TerrainEditor::save`, never the source). `None` when no source holds the map.
pub fn resolve_map_file(path: &Path, install: &Path) -> Option<PathBuf> {
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    let roots = map_source_roots(install);
    let rel = roots
        .iter()
        .find_map(|root| path.strip_prefix(root).ok())
        .map(Path::to_path_buf)
        .or_else(|| {
            // A path whose own last `map` folder starts the name: `.../map/campaign/x.map`.
            let parts: Vec<_> = path.components().collect();
            let at = parts
                .iter()
                .rposition(|c| c.as_os_str().eq_ignore_ascii_case("map"))?;
            Some(parts.get(at..)?.iter().collect::<PathBuf>())
        })?;
    let rel = rel.to_string_lossy().replace('\\', "/");
    if !rel.to_ascii_lowercase().starts_with("map/") {
        return None;
    }
    sf_mod::MapSources::new(&roots).find(&rel)
}

/// The platform's map file that exists on disk, searched through [`search_roots`].
#[cfg(test)]
pub fn locate(database: &Database, install: &Path, platform: u32) -> Option<PathBuf> {
    locate_with_mod(database, install, None, platform)
}

/// [`locate`] with the project's mod folder searched **first**: a map the mod adds (a platform its
/// `data/` overlay names) or shadows is the one the editor opens.
pub fn locate_with_mod(
    database: &Database,
    install: &Path,
    mod_dir: Option<&Path>,
    platform: u32,
) -> Option<PathBuf> {
    let file = map_file(database, platform)?;
    let mut roots: Vec<PathBuf> = mod_dir.map(Path::to_path_buf).into_iter().collect();
    roots.extend(search_roots(install));
    let loose = roots
        .into_iter()
        .find_map(|root| find_map_under(&root, &file));
    if loose.is_some() {
        return loose;
    }
    // No loose copy anywhere: the install's `map.ofpak` (the setup packs the maps by default).
    resolve_map_file(&map_path_under(install, &file), install)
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

    /// A 71-byte `platforms` row (`docs/FORMATS.md`): `PlatformID u32`, `Type u8`,
    /// `Filename Str64`, `StringID u16`.
    fn platform(platform: u32, kind: u8, file: &str, string_id: u16) -> Vec<u8> {
        let mut row = vec![0u8; 71];
        row[0..4].copy_from_slice(&platform.to_le_bytes());
        row[4] = kind;
        let bytes = file.as_bytes();
        let len = bytes.len().min(63);
        row[5..5 + len].copy_from_slice(&bytes[..len]);
        row[69..71].copy_from_slice(&string_id.to_le_bytes());
        row
    }

    /// A database whose platform table spells 63 twice: the used-up Leafshade row first, the
    /// Greyfell row after it (the install's own shape).
    fn fixture() -> Database {
        let payload = [
            platform(63, 1, "Campaign\\004_leafshade", 11),
            platform(1, 1, "Campaign\\001_liannon", 12),
            platform(63, 1, "Campaign\\000_Greyfell", 13),
            platform(209, 1, "Campaign3\\P209_Kathai", 14),
            platform(777, 1, "Nowhere\\not_shipped", 15),
        ]
        .concat();
        Database::parse(&crate::dbedit::model::testutil::cff(&[(
            PLATFORMS, 1, payload,
        )]))
        .expect("the fixture parses")
    }

    #[test]
    fn a_platforms_map_is_the_last_row_the_table_spells_for_it() {
        let database = fixture();
        assert_eq!(
            map_file(&database, 63).as_deref(),
            Some("Campaign\\000_Greyfell")
        );
        // And the index of every platform carries the same answer.
        assert_eq!(
            map_files(&database).get(&63).map(String::as_str),
            Some("Campaign\\000_Greyfell")
        );
        assert_eq!(
            map_file(&database, 209).as_deref(),
            Some("Campaign3\\P209_Kathai")
        );
        assert_eq!(map_file(&database, 9999), None);
    }

    #[test]
    fn the_stored_file_becomes_a_relative_map_path() {
        let path = map_relative("Campaign\\000_Greyfell");
        assert_eq!(path, PathBuf::from("Campaign").join("000_Greyfell.map"));
        // A file that already spells the extension, and one with forward slashes, too.
        assert_eq!(
            map_relative("Campaign/000_Greyfell.map"),
            PathBuf::from("Campaign").join("000_Greyfell.map")
        );
        let under = map_path_under(Path::new("C:\\install"), "Campaign\\000_Greyfell");
        assert!(
            under.ends_with("map/Campaign/000_Greyfell.map"),
            "{}",
            under.display()
        );
    }

    #[test]
    fn the_map_is_located_under_the_install_or_the_corpus() {
        let database = fixture();
        let dir = std::env::temp_dir().join(format!(
            "openforce-platform-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let install = dir.join("install");
        // The install is the first root, so a corpus in the environment cannot change the answer.
        let map = install
            .join("map")
            .join("Campaign")
            .join("000_Greyfell.map");
        std::fs::create_dir_all(map.parent().expect("the map's folder")).expect("a temp folder");
        std::fs::write(&map, b"not a map: only the name is asked for").expect("the map file");
        let found = locate(&database, &install, 63);
        assert_eq!(found, Some(map.clone()));
        // A platform whose file is nowhere is a clean `None`.
        assert_eq!(locate(&database, &install, 777), None);
        // The project's mod folder comes first: a map only the mod has is found, and its copy
        // shadows the install's.
        let mod_dir = dir.join("mod");
        let own = mod_dir
            .join("map")
            .join("Campaign")
            .join("000_Greyfell.map");
        std::fs::create_dir_all(own.parent().expect("the map's folder")).expect("a temp folder");
        std::fs::write(&own, b"the mod's copy").expect("the mod's map");
        assert_eq!(
            locate_with_mod(&database, &install, Some(&mod_dir), 63),
            Some(own)
        );
        assert_eq!(
            locate_with_mod(&database, &install, Some(&dir.join("nomod")), 63),
            Some(map)
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The campaign's map resolution goes through this module: its table keeps the last row's
    /// file, so the path it builds is the one this rule builds.
    #[test]
    fn the_campaigns_map_path_is_this_rule() {
        let database = fixture();
        let data = crate::campaign::data::CampaignData::from_database(
            database,
            Path::new("C:\\install"),
            None,
            Vec::new(),
        );
        let expected = map_path_under(
            Path::new("C:\\install"),
            &map_file(&fixture(), 63).expect("the platform's file"),
        );
        // Under the install, or - when the corpus holds the map - under the corpus: the same
        // relative path either way.
        let got = data.map_path(63).expect("a path");
        let relative = expected
            .strip_prefix("C:\\install")
            .expect("the path is under the install");
        assert!(got == expected || got.ends_with(relative), "{got:?}");
    }

    /// An install that keeps its maps only in `map.ofpak` opens a map by the path the dialog
    /// shows; the bytes come from the pack, through the cache, and a loose file wins.
    #[test]
    fn a_map_only_in_the_install_pack_resolves_by_its_path() {
        let install = std::env::temp_dir().join(format!("platform_pack_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&install);
        std::fs::create_dir_all(&install).expect("dir");
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new(
            "map/campaign/000_greyfell.map",
            b"from the pack".to_vec(),
        ));
        std::fs::write(install.join("map.ofpak"), writer.finish().expect("pack")).expect("write");

        let asked = install
            .join("map")
            .join("campaign")
            .join("000_Greyfell.map");
        let found = resolve_map_file(&asked, &install).expect("the pack serves the map");
        assert_eq!(std::fs::read(&found).expect("read"), b"from the pack");
        assert!(found.ends_with("000_Greyfell.map") || found.ends_with("000_greyfell.map"));
        // A map the pack does not hold, and a path outside any map folder, resolve to nothing.
        assert!(resolve_map_file(&install.join("map/campaign/none.map"), &install).is_none());
        assert!(resolve_map_file(&install.join("readme.txt"), &install).is_none());
        // A loose file is the answer as it is.
        let loose = install.join("loose.map");
        std::fs::write(&loose, b"x").expect("write");
        assert_eq!(resolve_map_file(&loose, &install), Some(loose));
        let _ = std::fs::remove_dir_all(&install);
    }
}

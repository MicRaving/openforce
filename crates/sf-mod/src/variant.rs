// SPDX-License-Identifier: GPL-3.0-or-later
//! Game variants: an **overhaul** is a whole replacement of the game's data that a player picks
//! for one session (`docs/spec/MOD-02-CUSTOM-CAMPAIGNS.md` section 6, MOD-02-29 .. MOD-02-40).
//!
//! The big overhauls (SpellForce Resurrection, the Campaign Mod, Revisited) ship as files that are
//! unpacked over the game folder: a new `GameData.cff`, new and changed maps, scripts, textures
//! and models. OpenForce never writes over the install, so the importer keeps those files in
//! `<mods>\<id>\game\` — the same layout as the game folder — and this module makes them the
//! session's game when the player picks the variant:
//!
//! * [`list`] finds the installed overhauls (`<mods>\*\sfmod.json` with `"kind": "overhaul"`);
//! * [`set_active`] names the picked one for this process (the menu sets it when a variant starts
//!   and clears it when the player returns to the main menu; `OPENFORCE_VARIANT` is the headless
//!   way). [`crate::ModSet::resolve`] then mounts the variant's tree under the mods and reads its
//!   `data\GameData.cff` as the database, so every caller gets the variant without a new
//!   parameter;
//! * saves go to [`save_folder`] and carry the variant in their mod list ([`save_marker`]), so a
//!   save is refused in the wrong variant ([`check_save`]).
//!
//! The original game is the case with no active variant: nothing here changes a byte of it.

use crate::manifest::{ModKind, ModManifest};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The folder of an overhaul that mirrors the game folder (`data\GameData.cff`, `map\`,
/// `script\`, `texture\`, ...).
pub const VARIANT_GAME_DIR: &str = "game";

/// The folder under the save root that holds every variant's own save folder.
pub const SAVE_VARIANTS_DIR: &str = "variants";

/// The prefix of the entry a variant's save carries in its mod list.
pub const SAVE_MARKER_PREFIX: &str = "overhaul:";

/// The environment variable that names the variant a run starts in (headless runs and tests).
pub const VARIANT_ENV: &str = "OPENFORCE_VARIANT";

/// The most overhauls one mods folder lists (a bound on a hostile folder).
pub const MAX_VARIANTS: usize = 32;

/// One installed overhaul.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variant {
    /// The manifest's id: the save folder name, the save marker and the `--variant` value.
    pub id: String,
    /// The title the menu shows (the manifest's `name`).
    pub title: String,
    pub author: String,
    pub description: String,
    pub version: String,
    /// The mod folder (`<mods>\<id>`).
    pub dir: PathBuf,
    /// The tree that mirrors the game folder (`<mods>\<id>\game`).
    pub game_dir: PathBuf,
}

impl Variant {
    /// Whether the variant is one package (`<mods>\<id>.ofpak`) rather than a folder.
    pub fn is_package(&self) -> bool {
        self.dir.is_file()
    }

    /// The variant's loose `GameData.cff` (`game\data\GameData.cff`), when it ships one there (a
    /// package's is read through [`crate::ModSet::load_database`]).
    pub fn data_cff(&self) -> Option<PathBuf> {
        let path = self.game_dir.join("data").join("GameData.cff");
        path.is_file().then_some(path)
    }

    /// The entry this variant's saves carry in their mod list.
    pub fn marker(&self) -> String {
        save_marker(&self.id)
    }
}

/// What a scan of the mods folder found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VariantScan {
    /// The usable overhauls, sorted by folder name.
    pub variants: Vec<Variant>,
    /// Why a folder that declares `"kind": "overhaul"` is not listed (no `game\` folder, a
    /// duplicate id, ...), for the log.
    pub notes: Vec<String>,
}

/// The overhauls installed under `mount_root\mods`. Folders only: a packed overhaul is reported
/// in the notes (unpack it, the layout is the folder's). A missing folder finds nothing.
pub fn list(mount_root: &Path) -> VariantScan {
    let mut scan = VariantScan::default();
    for found in crate::discover::scan_mod_folder(&mount_root.join("mods")) {
        let Some(manifest) = found.manifest.as_ref() else {
            continue;
        };
        if manifest.kind != ModKind::Overhaul {
            continue;
        }
        if scan.variants.len() >= MAX_VARIANTS {
            scan.notes.push(format!(
                "{}: more than {MAX_VARIANTS} overhauls; the rest are not listed",
                found.path.display()
            ));
            break;
        }
        match from_manifest(&found.path, manifest) {
            Ok(variant) => {
                if let Some(first) = scan.variants.iter().find(|v| v.id == variant.id) {
                    scan.notes.push(format!(
                        "{}: id \"{}\" is already used by {}",
                        found.path.display(),
                        variant.id,
                        first.dir.display()
                    ));
                } else {
                    scan.variants.push(variant);
                }
            }
            Err(reason) => scan
                .notes
                .push(format!("{}: {reason}", found.path.display())),
        }
    }
    scan
}

fn from_manifest(dir: &Path, manifest: &ModManifest) -> Result<Variant, String> {
    // The setup's import (`docs/MODS.md` 9): one package `<mods>\<id>.ofpak` whose entries sit at
    // the game folder's logical paths. The package is the variant's one layer.
    if dir.is_file() && crate::modfiles::ModFiles::is_package_path(dir) {
        return Ok(Variant {
            id: manifest.id.clone(),
            title: manifest.name.clone(),
            author: manifest.author.clone(),
            description: manifest.description.clone(),
            version: manifest.version.to_string(),
            dir: dir.to_path_buf(),
            game_dir: dir.to_path_buf(),
        });
    }
    if !dir.is_dir() {
        return Err("an overhaul is a folder or a package".into());
    }
    let game_dir = dir.join(VARIANT_GAME_DIR);
    if !game_dir.is_dir() {
        return Err(format!(
            "an overhaul keeps its files in a \"{VARIANT_GAME_DIR}\" folder; there is none"
        ));
    }
    Ok(Variant {
        id: manifest.id.clone(),
        title: manifest.name.clone(),
        author: manifest.author.clone(),
        description: manifest.description.clone(),
        version: manifest.version.to_string(),
        dir: dir.to_path_buf(),
        game_dir,
    })
}

/// `None`: nobody picked yet (the environment decides); `Some(None)`: the original was picked.
type ActiveSlot = Option<Option<String>>;

fn active_slot() -> &'static Mutex<ActiveSlot> {
    static ACTIVE: std::sync::OnceLock<Mutex<ActiveSlot>> = std::sync::OnceLock::new();
    ACTIVE.get_or_init(|| Mutex::new(None))
}

/// Pick the variant this process plays (`None`: the original, even when `OPENFORCE_VARIANT` is
/// set). The menu calls this when a variant starts and again with `None` when the player is back
/// at the main menu.
pub fn set_active(id: Option<&str>) {
    if let Ok(mut slot) = active_slot().lock() {
        *slot = Some(id.map(str::to_string));
    }
}

/// The variant this process plays: the one [`set_active`] named, else `OPENFORCE_VARIANT`, else
/// none (the original game).
pub fn active_id() -> Option<String> {
    let picked = active_slot().lock().ok().and_then(|slot| slot.clone());
    match picked {
        Some(choice) => choice,
        None => std::env::var(VARIANT_ENV)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty()),
    }
}

fn campaign_slot() -> &'static Mutex<Option<PathBuf>> {
    static SLOT: std::sync::OnceLock<Mutex<Option<PathBuf>>> = std::sync::OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// Name the payload folder of the custom campaign being played (`None`: no campaign). Its
/// `*.ofpak` files are the campaign's converted overrides and are mounted only while this is set
/// (MOD-02-40); the menu sets it at a campaign's start and clears it back at the main menu.
pub fn set_campaign_payload(payload: Option<&Path>) {
    if let Ok(mut slot) = campaign_slot().lock() {
        *slot = payload.map(Path::to_path_buf);
    }
}

/// The payload of the campaign being played, if one is.
pub fn campaign_payload() -> Option<PathBuf> {
    campaign_slot().lock().ok().and_then(|slot| slot.clone())
}

/// The `.ofpak` files directly in `dir`, by name: a variant's or a campaign's converted
/// overrides, in the order they mount (the later one wins).
pub fn paks_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paks: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && crate::campaign::is_pack_path(p))
        .collect();
    paks.sort();
    paks.truncate(MAX_LAYER_PAKS);
    paks
}

/// The folder of a variant or a campaign that holds its converted overrides (`.ofpak`).
pub const OVERRIDES_DIR: &str = "overrides";

/// The converted overrides a variant's or a campaign's own folder carries: `<dir>\overrides\*.ofpak`
/// by name, the later one winning. A folder without `overrides` carries none.
pub fn override_paks(dir: &Path) -> Vec<PathBuf> {
    paks_in(&dir.join(OVERRIDES_DIR))
}

/// The most `.ofpak` files one variant or campaign may carry.
pub const MAX_LAYER_PAKS: usize = 64;

/// The installed overhaul called `id`, if any.
pub fn find(mount_root: &Path, id: &str) -> Option<Variant> {
    list(mount_root).variants.into_iter().find(|v| v.id == id)
}

/// The entry a variant's save carries in its mod list.
pub fn save_marker(id: &str) -> String {
    format!("{SAVE_MARKER_PREFIX}{id}")
}

/// The variant a save's mod list names (`None`: the original game).
pub fn variant_of_mods(mods: &[String]) -> Option<&str> {
    mods.iter().find_map(|m| m.strip_prefix(SAVE_MARKER_PREFIX))
}

/// The folder a variant's saves live in: `<save root>\variants\<id>\` (MOD-02-34).
pub fn save_folder(save_root: &Path, id: &str) -> PathBuf {
    save_root.join(SAVE_VARIANTS_DIR).join(id)
}

/// Whether a save may be loaded in the running variant: `saved_mods` is the mod list the save
/// recorded, `active` the variant being played. The text is for the player.
pub fn check_save(saved_mods: &[String], active: Option<&str>) -> Result<(), String> {
    match (variant_of_mods(saved_mods), active) {
        (None, None) => Ok(()),
        (Some(saved), Some(now)) if saved == now => Ok(()),
        (Some(saved), Some(now)) => Err(format!(
            "this savegame belongs to the game variant \"{saved}\"; \"{now}\" is running"
        )),
        (Some(saved), None) => Err(format!(
            "this savegame belongs to the game variant \"{saved}\"; start that variant to load it"
        )),
        (None, Some(now)) => Err(format!(
            "this savegame belongs to the original game; the game variant \"{now}\" is running"
        )),
    }
}

/// A location-independent identity of a variant's files: the sorted relative paths and sizes
/// (no bytes: an overhaul is gigabytes), computed once per process per folder.
pub fn tree_identity(dir: &Path) -> String {
    type Cache = std::collections::HashMap<PathBuf, String>;
    static CACHE: std::sync::OnceLock<Mutex<Cache>> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(Cache::new()));
    if let Ok(map) = cache.lock() {
        if let Some(hit) = map.get(dir) {
            return hit.clone();
        }
    }
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>, depth: usize) {
        if depth > 32 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                walk(base, &path, out, depth + 1);
            } else {
                let rel = path
                    .strip_prefix(base)
                    .map(|p| p.to_string_lossy().replace('\\', "/").to_ascii_lowercase())
                    .unwrap_or_default();
                out.push(format!("{rel}\0{}", meta.len()));
            }
        }
    }
    let mut lines = Vec::new();
    walk(dir, dir, &mut lines, 0);
    lines.sort_unstable();
    let hash = format!(
        "{:016x}",
        sf_core::hash::fnv1a64(lines.join("\n").as_bytes())
    );
    if let Ok(mut map) = cache.lock() {
        map.insert(dir.to_path_buf(), hash.clone());
    }
    hash
}

/// A location-independent identity of one file (a layer's `.ofpak`): its name and size.
pub fn file_identity(file: &Path) -> String {
    let size = std::fs::metadata(file).map_or(0, |m| m.len());
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    format!(
        "{:016x}",
        sf_core::hash::fnv1a64(format!("{name}\0{size}").as_bytes())
    )
}

/// What reading an overhaul's `GameData.cff` found: the tables the reader decodes, the chunks it
/// keeps raw, and the tables whose record size is not the one the reader expects (new columns).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DatabaseReport {
    /// Why the file could not be read at all (then everything else is empty).
    pub error: Option<String>,
    pub tables: usize,
    pub records: usize,
    /// Chunk ids the reader has no field map for: kept byte for byte, not used.
    pub undecoded: Vec<u16>,
    /// `(chunk id, name, payload bytes that fit no whole record)`: the table's records do not
    /// divide the payload, so the rest is carried unread.
    pub remainders: Vec<(u16, String, usize)>,
}

impl DatabaseReport {
    /// Whether the database read without anything left over.
    pub fn is_clean(&self) -> bool {
        self.error.is_none() && self.undecoded.is_empty() && self.remainders.is_empty()
    }

    /// One line per finding, for the log.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(e) = &self.error {
            out.push(format!("GameData.cff cannot be read: {e}"));
            return out;
        }
        out.push(format!(
            "GameData.cff: {} tables, {} records",
            self.tables, self.records
        ));
        if !self.undecoded.is_empty() {
            out.push(format!(
                "GameData.cff: chunk(s) {:?} have no field map here and are kept unread",
                self.undecoded
            ));
        }
        for (id, name, rest) in &self.remainders {
            out.push(format!(
                "GameData.cff: table {id} ({name}) has {rest} byte(s) that fit no whole record; \
                 kept unread (a changed record layout?)"
            ));
        }
        out
    }
}

/// Read `cff` and say precisely what the reader could and could not decode. Never panics: a file
/// that does not parse is the report's `error`.
pub fn inspect_database(cff: &Path) -> DatabaseReport {
    match sf_data::Database::load(cff) {
        Ok(db) => report_of(&db),
        Err(e) => DatabaseReport {
            error: Some(e.to_string()),
            ..DatabaseReport::default()
        },
    }
}

/// [`inspect_database`] for a database that is already read (from a folder or from a pack).
pub fn report_of(db: &sf_data::Database) -> DatabaseReport {
    let mut report = DatabaseReport {
        tables: db.tables.len(),
        records: db.total_records(),
        undecoded: db.undecoded.iter().map(|u| u.id).collect(),
        ..DatabaseReport::default()
    };
    for table in &db.tables {
        if !table.trailing.is_empty() {
            report
                .remainders
                .push((table.id, table.name.clone(), table.trailing.len()));
        }
    }
    report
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

    fn write(root: &Path, rel: &str, text: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn overhaul(root: &Path, id: &str, title: &str, with_game: bool) {
        write(
            root,
            &format!("mods/{id}/sfmod.json"),
            &format!(
                r#"{{"id":"{id}","name":"{title}","version":"3","kind":"overhaul","author":"A"}}"#
            ),
        );
        if with_game {
            write(root, &format!("mods/{id}/game/map/x.map"), "m");
        }
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sf-variant-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn an_overhaul_is_listed_with_its_title() {
        let root = temp("list");
        overhaul(&root, "resurrection", "SpellForce Resurrection", true);
        write(&root, "mods/plain/sfmod.json", r#"{"id":"plain"}"#);
        let scan = list(&root);
        assert_eq!(scan.variants.len(), 1);
        assert_eq!(scan.variants[0].id, "resurrection");
        assert_eq!(scan.variants[0].title, "SpellForce Resurrection");
        assert_eq!(scan.variants[0].version, "3");
        assert!(scan.notes.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_overhaul_without_a_game_folder_is_reported_not_listed() {
        let root = temp("nogame");
        overhaul(&root, "empty", "Empty", false);
        let scan = list(&root);
        assert!(scan.variants.is_empty());
        assert!(
            scan.notes[0].contains("\"game\" folder"),
            "{:?}",
            scan.notes
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn no_mods_folder_is_the_original_only() {
        let root = temp("none");
        assert!(list(&root).variants.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_save_is_refused_in_the_wrong_variant() {
        let original: Vec<String> = Vec::new();
        let in_a = vec![save_marker("a"), "some-mod".to_string()];
        assert_eq!(check_save(&original, None), Ok(()));
        assert_eq!(check_save(&in_a, Some("a")), Ok(()));
        assert!(check_save(&in_a, Some("b")).unwrap_err().contains("\"a\""));
        assert!(check_save(&in_a, None)
            .unwrap_err()
            .contains("start that variant"));
        assert!(check_save(&original, Some("a"))
            .unwrap_err()
            .contains("original game"));
    }

    #[test]
    fn saves_go_to_the_variants_own_folder() {
        let root = Path::new("saves");
        assert_eq!(
            save_folder(root, "resurrection"),
            Path::new("saves").join("variants").join("resurrection")
        );
    }

    #[test]
    fn the_tree_identity_follows_files_not_the_location() {
        let a = temp("id-a");
        let b = temp("id-b");
        for root in [&a, &b] {
            write(root, "game/map/x.map", "12345");
        }
        assert_eq!(tree_identity(&a), tree_identity(&b));
        // Another file is another identity (the value is cached per path for the process).
        let c = temp("id-c");
        write(&c, "game/map/x.map", "12345");
        write(&c, "game/map/y.map", "1");
        assert_ne!(tree_identity(&a), tree_identity(&c));
        for d in [a, b, c] {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn an_unreadable_database_is_a_report_not_a_panic() {
        let root = temp("cff");
        write(&root, "bad.cff", "not a chunk file");
        let report = inspect_database(&root.join("bad.cff"));
        assert!(report.error.is_some());
        assert!(!report.is_clean());
        assert!(report.lines()[0].contains("cannot be read"));
        let _ = std::fs::remove_dir_all(&root);
    }
}

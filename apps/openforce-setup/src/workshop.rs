// SPDX-License-Identifier: GPL-3.0-or-later
//! Steam Workshop items on the Mods page: which ones the player is subscribed to, what each
//! holds, which of them are switched on and in what order, and how the switched-on ones reach
//! the conversion stages and the mod loader. Format facts and sources: `docs/spec/MOD-WORKSHOP.md`.
//!
//! # Discovery
//!
//! Steam's own roots (the registry, the usual folders - `sf_install::steam_roots`) name the
//! libraries (`steamapps/libraryfolders.vdf`, `sf_install::steam_libraries`). Each library's
//! `steamapps/workshop/content/<app>/<item>/` is one subscribed item; the folder name is the
//! numeric item id. Nothing there is ever written: an item is read in place.
//!
//! # What an item is
//!
//! An item folder holds `assets.pak` (the game's own `MASSIVE PAKFILE V 4.0` container) - or loose
//! files. What it holds decides its [`ItemKind`]: images are a **texture pack**, `mesh/` `skinning/`
//! `animation/` members a **model pack**, audio a **music pack**, `script/*.lua` or a database a
//! **mod overlay**. The Workshop has no title in any local file (`appworkshop_<app>.acf` lists ids,
//! sizes and times only), so a title is looked up on Steam by the page itself (the ids and nothing
//! else), once per item, and cached; the "Look up titles" button refreshes it.
//!
//! # Enabling and ordering
//!
//! Packs that go through the conversion (textures, models, music) are listed in
//! `<location>/workshop.json` in load order: the file's order is the order, **later items replace
//! earlier ones' files** - the rule `mods.json` uses for mods. An overlay item is a mod: enabling it
//! copies it into `<location>/mods/` (on the player's action) and switches it on in `mods.json`,
//! the one list the game's loader reads, so its order is that list's order.
//!
//! "Use on the Install page" merges the enabled packs of one family into
//! `<location>/modpacks/workshop-<family>/` in order - converting the files that need it is the
//! stage's job - and names that folder as the Install page's pack.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use sf_core::error::{Error, ErrorKind, R};

use crate::modpack::{self, Contents};

/// The cached titles.
pub const TITLES_FILE: &str = "workshop-titles.json";
/// The Steam API call that answers an item's title (public items, no key).
pub const DETAILS_URL: &str =
    "https://api.steampowered.com/ISteamRemoteStorage/GetPublishedFileDetails/v1/";
/// A title is at most this long (characters).
const MAX_TITLE: usize = 180;

/// What an item holds, in a word.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ItemKind {
    /// No pak, or a pak with no files in it.
    Empty,
    Textures,
    Models,
    Music,
    /// `script/*.lua`, a database or a mod manifest: a mod the loader mounts.
    Overlay,
    /// More than one of the above.
    Mixed,
    /// Files, but none of a kind OpenForce uses.
    Unknown,
}

impl ItemKind {
    pub fn label(self) -> &'static str {
        match self {
            ItemKind::Empty => "empty",
            ItemKind::Textures => "texture pack",
            ItemKind::Models => "model pack",
            ItemKind::Music => "music pack",
            ItemKind::Overlay => "mod (scripts/data)",
            ItemKind::Mixed => "mixed pack",
            ItemKind::Unknown => "not used by OpenForce",
        }
    }
}

/// A family of files an item can serve.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Family {
    Textures,
    Models,
    Music,
    Overlay,
}

/// What an item's file names say it is made of.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Breakdown {
    pub textures: usize,
    pub meshes: usize,
    pub music: usize,
    /// Of the audio files, the `.wav` ones. The audio converter only replaces what the install
    /// ships as MP3; a `.wav` fix replaces an original through the mod loader (its pak is
    /// mounted after the base, so its `sound/` file shadows the base copy).
    pub wav: usize,
    /// `.lua` files and `.cff` databases.
    pub overlay: usize,
    pub other: usize,
}

impl Breakdown {
    /// The families with files in them, in a fixed order.
    pub fn families(&self) -> Vec<Family> {
        let mut out = Vec::new();
        if self.textures > 0 {
            out.push(Family::Textures);
        }
        if self.meshes > 0 {
            out.push(Family::Models);
        }
        if self.music > 0 {
            out.push(Family::Music);
        }
        if self.overlay > 0 {
            out.push(Family::Overlay);
        }
        out
    }

    pub fn total(&self) -> usize {
        self.textures + self.meshes + self.music + self.overlay + self.other
    }

    pub fn kind(&self) -> ItemKind {
        let families = self.families();
        match families.as_slice() {
            [] if self.total() == 0 => ItemKind::Empty,
            [] => ItemKind::Unknown,
            [Family::Textures] => ItemKind::Textures,
            [Family::Models] => ItemKind::Models,
            [Family::Music] => ItemKind::Music,
            [Family::Overlay] => ItemKind::Overlay,
            _ => ItemKind::Mixed,
        }
    }

    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        for (n, what) in [
            (self.textures, "image(s)"),
            (self.meshes, "model file(s)"),
            (self.music, "audio file(s)"),
            (self.overlay, "script/data file(s)"),
            (self.other, "other"),
        ] {
            if n > 0 {
                parts.push(format!("{n} {what}"));
            }
        }
        if parts.is_empty() {
            "no files".to_string()
        } else {
            parts.join(", ")
        }
    }
}

/// Split the entries of a pack by family. A `.lua` file or a `.cff` database is the mod overlay
/// (what [`modpack`] calls "other" and the pack pickers ignore).
pub fn breakdown(contents: &Contents, entries: &[String]) -> Breakdown {
    let overlay = entries
        .iter()
        .filter(|e| {
            let lower = e.to_ascii_lowercase();
            lower.ends_with(".lua") || lower.ends_with(".cff") || lower.ends_with("sfmod.json")
        })
        .count();
    let wav = entries
        .iter()
        .filter(|e| e.to_ascii_lowercase().ends_with(".wav"))
        .count();
    Breakdown {
        textures: contents.textures,
        meshes: contents.meshes,
        music: contents.music,
        wav: wav.min(contents.music),
        overlay: overlay.min(contents.other),
        other: contents.other.saturating_sub(overlay),
    }
}

/// One subscribed item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// The Workshop item id (the folder's name).
    pub id: String,
    pub dir: PathBuf,
    /// The Steam library that holds it.
    pub library: PathBuf,
    /// The item's `.pak`, when it has one.
    pub pak: Option<PathBuf>,
    /// Bytes of every file in the folder.
    pub size: u64,
    pub title: Option<String>,
    pub parts: Breakdown,
    pub kind: ItemKind,
    /// Why the item cannot be read.
    pub problem: Option<String>,
}

impl Item {
    /// The title, else the id.
    pub fn name(&self) -> String {
        self.title.clone().unwrap_or_else(|| self.id.clone())
    }

    /// `true` when the item has nothing to install.
    pub fn is_empty(&self) -> bool {
        self.kind == ItemKind::Empty && self.problem.is_none()
    }
}

/// What a scan found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    pub libraries: Vec<PathBuf>,
    pub items: Vec<Item>,
    /// Things the player should know (an item found in two libraries, a folder that is not an item).
    pub notes: Vec<String>,
    /// How far Steam is with the OpenForce packs' items (MOD-WS-6; empty: none is published).
    pub packs: BTreeMap<crate::sources::Asset, Vec<crate::steampacks::Item>>,
}

/// The bytes of every file below `dir`.
pub fn dir_size(dir: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                total += meta.len();
            }
        }
    }
    total
}

/// Read one item folder in place.
pub fn read_item(dir: &Path, library: &Path, id: &str) -> Item {
    let size = dir_size(dir);
    let mut item = Item {
        id: id.to_string(),
        dir: dir.to_path_buf(),
        library: library.to_path_buf(),
        pak: None,
        size,
        title: None,
        parts: Breakdown::default(),
        kind: ItemKind::Empty,
        problem: None,
    };
    let has_files = std::fs::read_dir(dir)
        .map(|d| d.flatten().next().is_some())
        .unwrap_or(false);
    if !has_files {
        return item;
    }
    match modpack::identify(dir) {
        Ok(pack) => {
            if pack.format == modpack::Format::Pak {
                item.pak = Some(pack.source.clone());
            }
            item.parts = breakdown(&pack.contents, &pack.entries);
            item.kind = item.parts.kind();
        }
        Err(e) => {
            item.kind = ItemKind::Unknown;
            item.problem = Some(e.to_string());
        }
    }
    item
}

/// Every subscribed item of `app` in the Steam libraries `roots` name (see the module docs).
/// Items are ordered by id; one found in two libraries is listed once, from the first.
pub fn scan_roots(roots: &[PathBuf], app: u32) -> Scan {
    let libraries = sf_install::steam_libraries(roots);
    let mut scan = Scan {
        libraries: libraries.clone(),
        ..Scan::default()
    };
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for library in &libraries {
        let content = library
            .join("steamapps")
            .join("workshop")
            .join("content")
            .join(app.to_string());
        let Ok(entries) = std::fs::read_dir(&content) else {
            continue;
        };
        let mut dirs: Vec<(String, PathBuf)> = entries
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
            .collect();
        dirs.sort();
        for (name, path) in dirs {
            if name.is_empty() || !name.chars().all(|c| c.is_ascii_digit()) {
                scan.notes.push(format!(
                    "{}: not a Workshop item folder (its name is not a number)",
                    path.display()
                ));
                continue;
            }
            if !seen.insert(name.clone()) {
                scan.notes.push(format!(
                    "item {name} is in two Steam libraries: using the first, ignoring {}",
                    path.display()
                ));
                continue;
            }
            scan.items.push(read_item(&path, library, &name));
        }
    }
    scan.items
        .sort_by(|a, b| a.id.len().cmp(&b.id.len()).then_with(|| a.id.cmp(&b.id)));
    scan
}

/// The scan of this machine's Steam libraries.
pub fn scan_machine(app: u32) -> Scan {
    let mut scan = scan_roots(&sf_install::steam_roots(), app);
    scan.packs = crate::steampacks::read_machine(app);
    scan
}

// --- titles --------------------------------------------------------------------------------

/// Cached titles, `<location>/workshop-titles.json`: a JSON object `{ "<id>": "<title>" }`.
pub fn load_titles(location: &Path) -> BTreeMap<String, String> {
    std::fs::read_to_string(location.join(TITLES_FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_titles(location: &Path, titles: &BTreeMap<String, String>) -> R<()> {
    let text = serde_json::to_string_pretty(titles)
        .map_err(|e| Error::new(ErrorKind::Io).context(e.to_string()))?;
    std::fs::create_dir_all(location)
        .and_then(|()| std::fs::write(location.join(TITLES_FILE), text + "\n"))
        .map_err(|e| Error::new(ErrorKind::Io).context(format!("write {TITLES_FILE}: {e}")))
}

/// The titles the page should ask Steam for now: an item the cache does not hold and this session
/// has not asked about. The page does this by itself (the numeric id is not a name), once per
/// item; a failed answer is not asked for again by itself - the button is the refresh.
pub fn missing_titles(
    items: &[Item],
    titles: &BTreeMap<String, String>,
    asked: &BTreeSet<String>,
) -> Vec<String> {
    items
        .iter()
        .map(|i| i.id.clone())
        .filter(|id| !titles.contains_key(id) && !asked.contains(id))
        .collect()
}

/// A title as the page shows it: control characters become spaces, at most 180 characters.
pub fn clean_title(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_TITLE)
        .collect();
    let cleaned = cleaned.trim().to_string();
    (!cleaned.is_empty()).then_some(cleaned)
}

/// The titles in a `GetPublishedFileDetails` answer: only rows that succeeded, belong to `app`
/// and are one of the `asked` ids.
pub fn parse_details(json: &str, app: u32, asked: &[String]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return out;
    };
    let rows = value
        .get("response")
        .and_then(|r| r.get("publishedfiledetails"))
        .and_then(|r| r.as_array());
    for row in rows.into_iter().flatten() {
        let id = row.get("publishedfileid").and_then(|v| v.as_str());
        let ok = row.get("result").and_then(|v| v.as_i64()) == Some(1);
        let for_app = row.get("consumer_app_id").and_then(|v| v.as_u64()) == Some(u64::from(app));
        let title = row.get("title").and_then(|v| v.as_str());
        if let (Some(id), Some(title)) = (id, title) {
            if ok && for_app && asked.iter().any(|a| a == id) {
                if let Some(title) = clean_title(title) {
                    out.insert(id.to_string(), title);
                }
            }
        }
    }
    out
}

/// Ask Steam for the titles of `ids` (public items need no key). This sends the item ids and
/// nothing else; the Mods page calls it only when the player presses the button.
pub fn fetch_titles(ids: &[String], app: u32) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for chunk in ids.chunks(50) {
        let mut form: Vec<(String, String)> = vec![("itemcount".into(), chunk.len().to_string())];
        for (i, id) in chunk.iter().enumerate() {
            form.push((format!("publishedfileids[{i}]"), id.clone()));
        }
        let pairs: Vec<(&str, &str)> = form.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(std::time::Duration::from_secs(10))
            .timeout_read(std::time::Duration::from_secs(20))
            .user_agent("openforce-setup")
            .build();
        let response = agent
            .post(DETAILS_URL)
            .send_form(&pairs)
            .map_err(|e| format!("Steam: {e}"))?;
        let mut text = String::new();
        std::io::Read::read_to_string(
            &mut std::io::Read::take(response.into_reader(), 4 << 20),
            &mut text,
        )
        .map_err(|e| format!("Steam: {e}"))?;
        out.extend(parse_details(&text, app, chunk));
    }
    Ok(out)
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

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("openforce-workshop-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn item_dir(library: &Path, app: u32, id: &str) -> PathBuf {
        let dir = library
            .join("steamapps")
            .join("workshop")
            .join("content")
            .join(app.to_string())
            .join(id);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A fake Steam: a root whose `libraryfolders.vdf` names itself, a second library and one
    /// that does not exist.
    fn fake_steam(root: &Path) -> (PathBuf, PathBuf) {
        let main = root.join("Steam");
        let second = root.join("Games").join("SteamLibrary");
        std::fs::create_dir_all(main.join("steamapps")).unwrap();
        std::fs::create_dir_all(second.join("steamapps")).unwrap();
        let vdf = format!(
            "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"2\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n",
            main.display().to_string().replace('\\', "\\\\"),
            second.display().to_string().replace('\\', "\\\\"),
            root.join("Gone").display().to_string().replace('\\', "\\\\"),
        );
        std::fs::write(main.join("steamapps").join("libraryfolders.vdf"), vdf).unwrap();
        (main, second)
    }

    #[test]
    fn items_are_found_in_every_library_and_a_missing_one_is_skipped() {
        let root = scratch("scan");
        let (main, second) = fake_steam(&root);
        let a = item_dir(&main, 39540, "300");
        std::fs::write(a.join("loose.dds"), vec![0u8; 10]).unwrap();
        let b = item_dir(&second, 39540, "20");
        std::fs::write(b.join("song.mp3"), vec![0u8; 20]).unwrap();
        // Another game's item and a folder that is not an item id.
        item_dir(&main, 12345, "999");
        item_dir(&main, 39540, "notes");
        let scan = scan_roots(std::slice::from_ref(&main), 39540);
        assert_eq!(scan.libraries, vec![main, second]);
        let ids: Vec<&str> = scan.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["20", "300"]);
        assert_eq!(scan.items[0].kind, ItemKind::Music);
        assert_eq!(scan.items[1].kind, ItemKind::Textures);
        assert_eq!(scan.items[0].size, 20);
        assert!(scan.notes.iter().any(|n| n.contains("notes")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_item_in_two_libraries_is_listed_once() {
        let root = scratch("twice");
        let (main, second) = fake_steam(&root);
        for lib in [&main, &second] {
            let d = item_dir(lib, 39540, "77");
            std::fs::write(d.join("a.wav"), b"x").unwrap();
        }
        let scan = scan_roots(std::slice::from_ref(&main), 39540);
        assert_eq!(scan.items.len(), 1);
        assert_eq!(scan.items[0].library, main);
        assert!(scan.notes.iter().any(|n| n.contains("two Steam libraries")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn no_steam_is_an_empty_scan() {
        let root = scratch("none");
        let scan = scan_roots(&[root.join("nothing")], 39540);
        assert!(scan.items.is_empty() && scan.libraries.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_empty_folder_is_empty_and_a_script_item_is_an_overlay() {
        let root = scratch("kinds");
        let (main, _) = fake_steam(&root);
        item_dir(&main, 39540, "1");
        let d = item_dir(&main, 39540, "2");
        std::fs::create_dir_all(d.join("script")).unwrap();
        std::fs::write(d.join("script").join("a.lua"), b"x = 1").unwrap();
        let d = item_dir(&main, 39540, "3");
        std::fs::write(d.join("a.dds"), b"x").unwrap();
        std::fs::write(d.join("b.wav"), b"x").unwrap();
        let scan = scan_roots(&[main], 39540);
        let kinds: Vec<(&str, ItemKind)> =
            scan.items.iter().map(|i| (i.id.as_str(), i.kind)).collect();
        assert_eq!(
            kinds,
            vec![
                ("1", ItemKind::Empty),
                ("2", ItemKind::Overlay),
                ("3", ItemKind::Mixed)
            ]
        );
        assert!(scan.items[0].is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The page asks Steam by itself for a title the cache does not hold, once per item: an id
    /// asked about (answered or not) is not asked again, and the cached ones never are.
    #[test]
    fn only_an_uncached_unasked_item_gets_its_title_looked_up() {
        let root = scratch("missing");
        let (main, _) = fake_steam(&root);
        for id in ["11", "22", "33"] {
            let d = item_dir(&main, 39540, id);
            std::fs::write(d.join("a.dds"), b"x").unwrap();
        }
        let scan = scan_roots(&[main], 39540);
        let mut titles = BTreeMap::new();
        titles.insert("11".to_string(), "cached".to_string());
        let mut asked = BTreeSet::new();
        // Only the two the cache does not hold are asked.
        assert_eq!(
            missing_titles(&scan.items, &titles, &asked),
            vec!["22", "33"]
        );
        asked.extend(["22".to_string(), "33".to_string()]);
        // Asked and cached: nothing left, so the page cannot loop on a refusal or a missing item.
        assert!(missing_titles(&scan.items, &titles, &asked).is_empty());
        // Dropping an entry from the cache makes it wanted again (a cached file was edited).
        titles.remove("11");
        assert_eq!(missing_titles(&scan.items, &titles, &asked), vec!["11"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn titles_come_from_the_answer_for_this_app_and_these_ids_only() {
        let json = r#"{"response":{"result":1,"resultcount":4,"publishedfiledetails":[
            {"publishedfileid":"1","result":1,"consumer_app_id":39540,"title":"High Res\tTextures"},
            {"publishedfileid":"2","result":9,"consumer_app_id":39540,"title":"gone"},
            {"publishedfileid":"3","result":1,"consumer_app_id":440,"title":"other game"},
            {"publishedfileid":"4","result":1,"consumer_app_id":39540,"title":"not asked"}]}}"#;
        let got = parse_details(json, 39540, &["1".into(), "2".into(), "3".into()]);
        assert_eq!(got.len(), 1);
        assert_eq!(got.get("1").map(String::as_str), Some("High Res Textures"));
        assert!(parse_details("not json", 39540, &["1".into()]).is_empty());
        assert_eq!(clean_title("  \n "), None);
        assert_eq!(clean_title(&"x".repeat(300)).map(|t| t.len()), Some(180));
    }

    #[test]
    #[ignore = "network: asks Steam for the titles of the items on this machine"]
    fn live_titles_of_this_machine() {
        let Some(out) = std::env::var_os("WORKSHOP_TITLES_OUT").map(PathBuf::from) else {
            return;
        };
        let scan = scan_machine(39540);
        let ids: Vec<String> = scan.items.iter().map(|i| i.id.clone()).collect();
        let titles = fetch_titles(&ids, 39540).unwrap();
        println!("{titles:?}");
        assert!(!titles.is_empty());
        save_titles(&out, &titles).unwrap();
    }

    /// The five items of the owner's machine (skips elsewhere).
    #[test]
    fn the_real_workshop_items_are_kinded() {
        let Some(library) = std::env::var_os("SPELLFORCE_WORKSHOP_LIBRARY")
            .map(PathBuf::from)
            .or_else(|| {
                let p = PathBuf::from(r"D:\Program Files\Steam");
                p.join("steamapps").is_dir().then_some(p)
            })
        else {
            return;
        };
        let scan = scan_roots(&[library], 39540);
        for item in &scan.items {
            println!(
                "{} {:>12} B {:<20} {} ({})",
                item.id,
                item.size,
                item.kind.label(),
                item.parts.describe(),
                item.pak
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            );
        }
        let find = |id: &str| scan.items.iter().find(|i| i.id == id);
        if let Some(i) = find("2686959980") {
            assert_eq!(i.kind, ItemKind::Textures);
        }
        if let Some(i) = find("2687895448") {
            assert_eq!(i.kind, ItemKind::Textures);
        }
        if let Some(i) = find("2689188163") {
            assert_eq!(i.kind, ItemKind::Music);
        }
        if let Some(i) = find("3451871593") {
            assert_eq!(i.kind, ItemKind::Music);
        }
        if let Some(i) = find("3483794328") {
            assert_eq!(i.kind, ItemKind::Overlay);
        }
    }
}

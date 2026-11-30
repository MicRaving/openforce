// SPDX-License-Identifier: GPL-3.0-or-later
//! Which textures the game's UI draws with, by screen (`docs/spec/UI-SKINS.md`).
//!
//! The list is **derived, never written by hand** (`UI-SKINS-01`):
//!
//! * the install's `mesh/`, `texture/` and `cursor/` trees are enumerated - its `pak/` archives
//!   through `sf_io::vfs::Vfs`, its loose folders read directly, and the unpacked corpus
//!   (`SPELLFORCE_CORPUS`) over them;
//! * every UI mesh is parsed with `sf_assets::MsbDocument`, and the texture stems its material
//!   blocks name are resolved with the engine's probe order (`sf_ui::assets::texture_candidates`:
//!   `texture/<stem>.tga`, `.dds`, then `_l12` down to `_l0`, `UI-01-03`);
//! * a texture belongs to each screen whose meshes name it; a screen is a family of mesh names
//!   ([`SCREENS`], first match wins).
//!
//! The cursors are the one family the meshes do not name: the engine's cursor manager reads
//! `cursor/<name>.tga` through `cursor/ui_cursor_hotspots.des` (`sf_ui::cursor`, `UI-01-35`), so
//! the `cursor/` folder is the screen's own source.
//!
//! # Reading the art
//!
//! [`Assets`] reads in the order the game does (`apps/openforce/src/shell/ui_art.rs`): the run's
//! mod first, then the install's loose files, then its paks. A texture the mod replaced therefore
//! reads as the mod's copy, which is what the panel previews.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use sf_assets::MsbDocument;
use sf_io::vfs::Vfs;

/// How many meshes one screen is parsed from; a broken tree cannot cost more than this.
const MAX_SCREEN_MESHES: usize = 4096;

/// How many textures one screen lists.
const MAX_SCREEN_TEXTURES: usize = 4096;

/// One screen of the game's UI and the mesh names that draw it.
///
/// `mesh_prefixes` are prefixes of a mesh's name without its `mesh/` folder and extension
/// (`ui_mainmenu_bg_sf1`); `folders` are whole relative folders whose pictures the screen loads
/// without a mesh.
#[derive(Clone, Copy, Debug)]
pub struct ScreenRule {
    /// The stable key a scripted step and the spec use (`main-menu`).
    pub key: &'static str,
    /// The name the panel shows, in sentence case.
    pub name: &'static str,
    /// Mesh-name prefixes that belong to the screen.
    pub mesh_prefixes: &'static [&'static str],
    /// Relative folders whose pictures belong to the screen (no mesh names them).
    pub folders: &'static [&'static str],
}

/// The screens, in the panel's order. **First match wins**, so a family that shares a prefix with a
/// broader one is listed before it: `ui_mainmenu_bg_loading*` is a loading screen, not the menu.
pub const SCREENS: [ScreenRule; 7] = [
    ScreenRule {
        key: "loading",
        name: "Loading screens",
        mesh_prefixes: &["ui_mainmenu_bg_loading", "ui_oth_loadingbar"],
        folders: &[],
    },
    ScreenRule {
        key: "cursors",
        name: "Cursors",
        mesh_prefixes: &[],
        folders: &["cursor/"],
    },
    ScreenRule {
        key: "dialogs",
        name: "Dialogs",
        mesh_prefixes: &["ui_dia_"],
        folders: &[],
    },
    ScreenRule {
        key: "fonts",
        name: "Fonts",
        mesh_prefixes: &["font_"],
        folders: &[],
    },
    ScreenRule {
        key: "hero",
        name: "Hero and inventory",
        mesh_prefixes: &[
            "ui_item_",
            "ui_skirmish_",
            "ui_btn_nav_",
            "ui_btn_pregame_avatar_",
            "ui_oth_itemslot",
            "ui_oth_icon_",
        ],
        folders: &[],
    },
    ScreenRule {
        key: "main-menu",
        name: "Main menu",
        mesh_prefixes: &["ui_mainmenu", "ui_splashscreen", "ui_logo"],
        folders: &[],
    },
    // Everything else the UI draws (the HUD's buttons, frames, atlases, spell and unit buttons).
    ScreenRule {
        key: "hud",
        name: "HUD",
        mesh_prefixes: &["ui_"],
        folders: &[],
    },
];

/// The screen a mesh (its path, `mesh/<name>.msb`) belongs to, first match wins.
pub fn screen_of_mesh(path: &str) -> Option<usize> {
    let stem = mesh_stem(path)?;
    SCREENS.iter().position(|rule| {
        rule.mesh_prefixes
            .iter()
            .any(|prefix| stem.starts_with(prefix))
    })
}

/// A mesh's name without its folder and extension (`mesh/ui_mainmenu_bg_sf1.msb` ->
/// `ui_mainmenu_bg_sf1`).
fn mesh_stem(path: &str) -> Option<&str> {
    let name = path.rsplit('/').next()?;
    let (stem, extension) = name.rsplit_once('.')?;
    if !extension.eq_ignore_ascii_case("msb") && !extension.eq_ignore_ascii_case("msh") {
        return None;
    }
    Some(stem)
}

/// One texture the UI draws with: the file the engine finally opens and the stem that named it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkinTexture {
    /// The texture stem a material block (or a cursor table) names.
    pub stem: String,
    /// The file the probe found, relative to the install's root (`texture/ui_cnt16.dds`).
    pub path: String,
}

impl SkinTexture {
    /// The file's own name without its folder (`ui_cnt16.dds`), for a label.
    pub fn file_name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

/// What one screen draws with.
#[derive(Clone, Debug, Default)]
pub struct ScreenTextures {
    /// How many of the screen's meshes were parsed (the family's size, before textures dedupe).
    pub meshes: usize,
    /// The screen's textures, sorted by stem.
    pub textures: Vec<SkinTexture>,
}

/// The install's UI art, read the way the game reads it.
///
/// Mod first, then the install's loose folders (and the unpacked corpus, which stands in for them
/// in the tests and the captures), then the mounted paks.
pub struct Assets {
    mod_dir: Option<PathBuf>,
    /// The folders read directly, in order: the install, then the corpus.
    dirs: Vec<PathBuf>,
    /// The install's base mount: `base.ofpak`, a loose `pak/` folder over it, `patches/` over both
    /// (`crate::install::base_mount_into`, the game's own rule).
    vfs: Vfs,
    /// How many mounts the base data contributed (0 when the install ships none).
    paks: usize,
}

/// The names a path may be built from: no empty or `..` part ever reaches the disk.
fn safe_parts(path: &str) -> Vec<&str> {
    path.split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != "." && *part != "..")
        .collect()
}

impl Assets {
    /// The art of `install` with `mod_dir` over it. A missing install leaves an empty source
    /// (the paks are simply not mounted), never an error.
    pub fn open(install: Option<&Path>, mod_dir: Option<&Path>) -> Assets {
        let mut vfs = Vfs::new();
        let mut dirs = Vec::new();
        if let Some(install) = install {
            dirs.push(install.to_path_buf());
            // The install's base data as the game mounts it: a packed install's `base.ofpak`, a
            // loose `pak/` folder, the delivery's patches.
            crate::install::base_mount_into(&mut vfs, install);
        }
        let paks = vfs.mounts().len();
        if let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS") {
            let corpus = PathBuf::from(corpus);
            if corpus.is_dir() && !dirs.iter().any(|dir| dir == &corpus) {
                dirs.push(corpus);
            }
        }
        Assets {
            mod_dir: mod_dir.map(Path::to_path_buf),
            dirs,
            vfs,
            paks,
        }
    }

    /// How many paks are mounted (a stat line for the panel and the tests).
    pub fn paks(&self) -> usize {
        self.paks
    }

    /// The bytes of `path` as the game reads them: the mod first, then the loose folders, then the
    /// paks.
    pub fn read(&self, path: &str) -> Option<Vec<u8>> {
        let parts = safe_parts(path);
        if parts.is_empty() {
            return None;
        }
        self.read_mod(&parts)
            .or_else(|| self.read_dirs(&parts))
            .or_else(|| self.read_paks(&parts))
    }

    /// The bytes of the **shipped** file: the mod's copy is skipped. This is what a replacement
    /// is compared against when it is replaced again.
    pub fn read_shipped(&self, path: &str) -> Option<Vec<u8>> {
        let parts = safe_parts(path);
        if parts.is_empty() {
            return None;
        }
        self.read_dirs(&parts).or_else(|| self.read_paks(&parts))
    }

    fn read_mod(&self, parts: &[&str]) -> Option<Vec<u8>> {
        let mod_dir = self.mod_dir.as_ref()?;
        let mut full = mod_dir.clone();
        for part in parts {
            full.push(part);
        }
        // A replacement or a restore waits for the one Save (B5): the editor reads what it will
        // write. The decoder's worker thread has no staging store, so it reads the disk.
        crate::staged::read(&full)
    }

    fn read_dirs(&self, parts: &[&str]) -> Option<Vec<u8>> {
        for root in &self.dirs {
            let mut full = root.clone();
            for part in parts {
                full.push(part);
            }
            if let Ok(bytes) = std::fs::read(&full) {
                return Some(bytes);
            }
        }
        None
    }

    fn read_paks(&self, parts: &[&str]) -> Option<Vec<u8>> {
        if self.paks == 0 {
            return None;
        }
        self.vfs.read_virtual(&parts.join("/")).ok()
    }

    /// Every path the sources hold, normalised (`mesh/ui_mainmenu_bg_sf1.msb`).
    ///
    /// The paks' whole index is walked; for the loose folders only `mesh/`, `texture/` and
    /// `cursor/` are listed, which is the UI's own share of a tree that also carries maps and
    /// models.
    pub fn keys(&self) -> Vec<String> {
        let mut keys: BTreeSet<String> = BTreeSet::new();
        for key in self.vfs.keys() {
            keys.insert(key.to_string());
        }
        for root in &self.dirs {
            for folder in ["mesh", "texture", "cursor"] {
                let Ok(entries) = std::fs::read_dir(root.join(folder)) else {
                    continue;
                };
                for entry in entries.flatten() {
                    if !entry.path().is_file() {
                        continue;
                    }
                    if let Ok(name) = entry.file_name().into_string() {
                        keys.insert(format!("{folder}/{}", name.to_ascii_lowercase()));
                    }
                }
            }
        }
        keys.into_iter().collect()
    }
}

/// The UI's art of an install, grouped by screen and computed once per screen.
pub struct Inventory {
    assets: Assets,
    /// Every mesh the sources hold (`mesh/<name>.msb` / `.msh`), sorted.
    meshes: Vec<String>,
    /// Every texture file the sources hold, for the probe to look through.
    textures: BTreeSet<String>,
    /// Every file in the screens' own folders (the cursors).
    folders: Vec<String>,
    /// The screens computed so far, index-aligned with [`SCREENS`].
    screens: Vec<Option<ScreenTextures>>,
}

impl Inventory {
    /// The art of `install` with `mod_dir` over it.
    pub fn open(install: Option<&Path>, mod_dir: Option<&Path>) -> Inventory {
        let assets = Assets::open(install, mod_dir);
        let mut meshes = Vec::new();
        let mut textures = BTreeSet::new();
        let mut folders = Vec::new();
        for key in assets.keys() {
            let lower = key.to_ascii_lowercase();
            if lower.starts_with("mesh/") && mesh_stem(&lower).is_some() {
                meshes.push(lower);
            } else if lower.starts_with("texture/") {
                textures.insert(lower);
            } else if SCREENS
                .iter()
                .flat_map(|rule| rule.folders.iter())
                .any(|folder| lower.starts_with(folder))
            {
                folders.push(lower);
            }
        }
        meshes.sort();
        meshes.dedup();
        folders.sort();
        folders.dedup();
        Inventory {
            assets,
            meshes,
            textures,
            folders,
            screens: SCREENS.iter().map(|_| None).collect(),
        }
    }

    /// The assets the inventory was built from (the panel reads pictures through them).
    pub fn assets(&self) -> &Assets {
        &self.assets
    }

    /// Whether anything was found at all.
    pub fn is_empty(&self) -> bool {
        self.meshes.is_empty() && self.textures.is_empty() && self.folders.is_empty()
    }

    /// How many meshes the sources hold.
    pub fn mesh_count(&self) -> usize {
        self.meshes.len()
    }

    /// The textures of screen `index`, computed on first ask and kept.
    pub fn screen(&mut self, index: usize) -> &ScreenTextures {
        if self.screens.get(index).is_some_and(Option::is_none) {
            let computed = self.compute(index);
            if let Some(slot) = self.screens.get_mut(index) {
                *slot = Some(computed);
            }
        }
        static EMPTY: ScreenTextures = ScreenTextures {
            meshes: 0,
            textures: Vec::new(),
        };
        self.screens
            .get(index)
            .and_then(Option::as_ref)
            .unwrap_or(&EMPTY)
    }

    /// Derive one screen's textures: parse its meshes, resolve their material stems, add the
    /// pictures its folders hold.
    fn compute(&self, index: usize) -> ScreenTextures {
        let Some(rule) = SCREENS.get(index) else {
            return ScreenTextures::default();
        };
        let mut screen = ScreenTextures::default();
        let mut stems: BTreeSet<String> = BTreeSet::new();
        for path in &self.meshes {
            if screen.meshes >= MAX_SCREEN_MESHES {
                break;
            }
            // A mesh belongs to the first family that matches (`screen_of_mesh`): a loading
            // screen's mesh is not also a main-menu mesh, though both start with `ui_mainmenu`.
            // A *texture* two screens' meshes both name is listed under each of them.
            if screen_of_mesh(path) != Some(index) {
                continue;
            }
            let Some(bytes) = self.assets.read(path) else {
                continue;
            };
            let Ok(document) = MsbDocument::parse(&bytes) else {
                continue;
            };
            screen.meshes += 1;
            for submesh in 0..document.submeshes.len() {
                for stem in [
                    document.material_texture_name(submesh),
                    document.material_second_texture_name(submesh),
                ]
                .into_iter()
                .flatten()
                {
                    let stem = stem.trim().to_ascii_lowercase();
                    if !stem.is_empty() {
                        stems.insert(stem);
                    }
                }
            }
        }
        let mut textures: Vec<SkinTexture> = Vec::new();
        for stem in stems {
            if textures.len() >= MAX_SCREEN_TEXTURES {
                break;
            }
            if let Some(path) = self.resolve(&stem) {
                textures.push(SkinTexture { stem, path });
            }
        }
        // The pictures a screen's own folder holds (the cursors): their file name is the name the
        // engine asks for, so the stem is the file's stem.
        for folder in rule.folders {
            for path in self.folders.iter().filter(|path| path.starts_with(folder)) {
                if textures.len() >= MAX_SCREEN_TEXTURES {
                    break;
                }
                // The folder also holds tables (`ui_cursor_hotspots.des`): only pictures count.
                let is_picture = path.rsplit_once('.').is_some_and(|(_, ext)| {
                    ["tga", "dds", "png"].contains(&ext.to_ascii_lowercase().as_str())
                });
                if !is_picture {
                    continue;
                }
                let stem = path
                    .rsplit('/')
                    .next()
                    .and_then(|name| name.rsplit_once('.').map(|(stem, _)| stem))
                    .unwrap_or(path)
                    .to_string();
                if !textures.iter().any(|texture| texture.path == *path) {
                    textures.push(SkinTexture {
                        stem,
                        path: path.clone(),
                    });
                }
            }
        }
        textures.sort_by(|a, b| a.stem.cmp(&b.stem).then_with(|| a.path.cmp(&b.path)));
        screen.textures = textures;
        screen
    }

    /// The textures (by file path) that two or more screens' meshes draw, with the screens'
    /// indices. Computes every screen.
    #[allow(dead_code)] // kept for scripted runs and tests
    pub fn shared(&mut self) -> Vec<(String, Vec<usize>)> {
        let mut users: std::collections::BTreeMap<String, Vec<usize>> =
            std::collections::BTreeMap::new();
        for index in 0..SCREENS.len() {
            for texture in self.screen(index).textures.clone() {
                users.entry(texture.path).or_default().push(index);
            }
        }
        users
            .into_iter()
            .filter(|(_, screens)| screens.len() > 1)
            .collect()
    }

    /// The file the engine's probe finds for `stem`, in the engine's own order (`UI-01-03`).
    pub fn resolve(&self, stem: &str) -> Option<String> {
        sf_ui::assets::texture_candidates(stem)
            .into_iter()
            .find(|candidate| self.textures.contains(candidate))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mesh_belongs_to_the_first_family_that_matches() {
        let at = |path: &str| screen_of_mesh(path).map(|index| SCREENS[index].key);
        assert_eq!(at("mesh/ui_mainmenu_bg_loading_sf1.msb"), Some("loading"));
        assert_eq!(at("mesh/ui_oth_loadingbar.msb"), Some("loading"));
        assert_eq!(at("mesh/ui_mainmenu_bg_sf1.msb"), Some("main-menu"));
        assert_eq!(at("mesh/ui_splashscreen_sf1.msb"), Some("main-menu"));
        assert_eq!(at("mesh/ui_btn_qs_action_default.msb"), Some("hud"));
        assert_eq!(at("mesh/ui_cnt_top_border.msb"), Some("hud"));
        assert_eq!(at("mesh/ui_dia_attention.msb"), Some("dialogs"));
        assert_eq!(at("mesh/ui_item_quest_ring_gold_01.msb"), Some("hero"));
        assert_eq!(at("mesh/ui_btn_nav_male_default.msb"), Some("hero"));
        assert_eq!(at("mesh/font_fonttable_1024_18px.msb"), Some("fonts"));
        // A `.msh` is a mesh too (the masks ship as both).
        assert_eq!(at("mesh/ui_btn_qs_action_alpha.msh"), Some("hud"));
        // Not a mesh: no screen.
        assert_eq!(screen_of_mesh("mesh/building_human_farm.msb"), None);
        assert_eq!(screen_of_mesh("texture/ui_cnt16.dds"), None);
        assert_eq!(screen_of_mesh("mesh/no_extension"), None);
    }

    #[test]
    fn the_screen_table_is_ordered_and_named() {
        // The first-match rule needs the loading screens before the menu they share a prefix with.
        let loading = SCREENS
            .iter()
            .position(|rule| rule.key == "loading")
            .unwrap_or(usize::MAX);
        let menu = SCREENS
            .iter()
            .position(|rule| rule.key == "main-menu")
            .unwrap_or(0);
        assert!(loading < menu);
        for rule in &SCREENS {
            assert!(!rule.key.is_empty() && !rule.name.is_empty());
            // Sentence case: the first letter is upper, the rest is not screaming.
            assert!(rule.name.chars().next().is_some_and(char::is_uppercase));
            assert!(!rule.mesh_prefixes.is_empty() || !rule.folders.is_empty());
        }
    }

    #[test]
    fn a_missing_install_lists_nothing_instead_of_failing() {
        let corpus = std::env::var_os("SPELLFORCE_CORPUS").filter(|value| !value.is_empty());
        let mut inventory = Inventory::open(None, None);
        // Without a corpus there is nothing to read; with one the corpus stands in (it is a
        // source whenever it is set), so only the zero-pak and safety facts hold here.
        if corpus.is_none() {
            assert!(inventory.is_empty());
            assert_eq!(inventory.mesh_count(), 0);
            for index in 0..SCREENS.len() {
                assert!(inventory.screen(index).textures.is_empty());
            }
        }
        assert_eq!(inventory.assets().paks(), 0);
        // A screen index outside the table is empty too, and a nonsense path reads nothing.
        assert!(inventory.screen(SCREENS.len()).textures.is_empty());
        assert!(inventory
            .assets()
            .read("texture/zzz_not_a_shipped_file.tga")
            .is_none());
    }

    /// The corpus: every screen finds its art, and the files it names really exist.
    #[test]
    fn corpus_the_screens_find_their_art() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from) else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        if !install.is_dir() {
            println!("skip: the install folder does not exist");
            return;
        }
        let mut inventory = Inventory::open(Some(&install), None);
        let mut report = Vec::new();
        for (index, rule) in SCREENS.iter().enumerate() {
            let screen = inventory.screen(index);
            report.push(format!(
                "{}: {} textures from {} meshes",
                rule.key,
                screen.textures.len(),
                screen.meshes
            ));
            assert!(
                !screen.textures.is_empty(),
                "{} has no textures; is the install's art where the engine reads it?",
                rule.key
            );
        }
        println!("{}", report.join("\n"));
        // The main menu's picture is the `ui_mainmenu<slice>` atlas (UI-01-03).
        let menu = inventory
            .screen(
                SCREENS
                    .iter()
                    .position(|r| r.key == "main-menu")
                    .unwrap_or(0),
            )
            .textures
            .clone();
        assert!(
            menu.iter()
                .any(|texture| texture.stem.starts_with("ui_mainmenu")),
            "the main menu names the ui_mainmenu atlas: {menu:?}"
        );
        assert!(
            menu.iter()
                .all(|texture| texture.path.starts_with("texture/")),
            "every main-menu texture is a texture/ file"
        );
        // The font sheets are the fonts screen's, and they are big 2048-px atlases.
        let fonts = inventory
            .screen(SCREENS.iter().position(|r| r.key == "fonts").unwrap_or(3))
            .textures
            .clone();
        assert!(
            fonts
                .iter()
                .any(|texture| texture.stem.starts_with("font_fonttable_")),
            "the fonts screen names the font sheets"
        );
        // The cursors come from the folder, not from a mesh.
        let cursors = inventory
            .screen(SCREENS.iter().position(|r| r.key == "cursors").unwrap_or(1))
            .textures
            .clone();
        assert!(
            cursors
                .iter()
                .all(|texture| texture.path.starts_with("cursor/")),
            "a cursor is a cursor/ file: {cursors:?}"
        );
        assert!(cursors.len() >= 8, "the shipped cursor set is larger");
    }

    /// The corpus: a texture two screens' meshes draw is listed under each, and the main menu no
    /// longer holds the loading screens' meshes.
    #[test]
    fn corpus_a_shared_texture_is_listed_under_every_screen_that_draws_it() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from) else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        if !install.is_dir() {
            return;
        }
        let mut inventory = Inventory::open(Some(&install), None);
        let shared = inventory.shared();
        let mut by_pair: std::collections::BTreeMap<String, usize> = Default::default();
        for (_, screens) in &shared {
            let names: Vec<&str> = screens.iter().map(|i| SCREENS[*i].key).collect();
            *by_pair.entry(names.join("+")).or_default() += 1;
        }
        println!("shared textures: {} {by_pair:?}", shared.len());
        for (index, rule) in SCREENS.iter().enumerate() {
            let screen = inventory.screen(index);
            println!(
                "{}: {} textures, {} meshes",
                rule.key,
                screen.textures.len(),
                screen.meshes
            );
        }
        for (path, screens) in &shared {
            for index in screens {
                assert!(inventory
                    .screen(*index)
                    .textures
                    .iter()
                    .any(|texture| &texture.path == path));
            }
        }
    }

    /// The corpus: the probe resolves a stem to the file the game opens, and a mod's copy reads
    /// first.
    #[test]
    fn corpus_a_mod_reads_over_the_install_and_the_shipped_file_stays_reachable() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from) else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let root =
            std::env::temp_dir().join(format!("sfedit-uiskin-assets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mod_dir = root.join("mod");
        std::fs::create_dir_all(mod_dir.join("texture")).unwrap();
        let shipped = Assets::open(Some(&install), None);
        let mut inventory = Inventory::open(Some(&install), None);
        let menu = SCREENS
            .iter()
            .position(|r| r.key == "main-menu")
            .unwrap_or(0);
        let Some(texture) = inventory.screen(menu).textures.first().cloned() else {
            println!("skip: the install has no main-menu texture");
            return;
        };
        let Some(bytes) = shipped.read_shipped(&texture.path) else {
            println!("skip: {} does not read", texture.path);
            return;
        };
        assert_eq!(
            shipped.read(&texture.path).as_ref(),
            Some(&bytes),
            "without a mod the shipped file is the one read"
        );
        std::fs::write(mod_dir.join(&texture.path), b"mod copy").unwrap();
        let with_mod = Assets::open(Some(&install), Some(&mod_dir));
        assert_eq!(
            with_mod.read(&texture.path).as_deref(),
            Some(&b"mod copy"[..]),
            "a mod's copy is read first (ui_art.rs)"
        );
        assert_eq!(
            with_mod.read_shipped(&texture.path).as_ref(),
            Some(&bytes),
            "the shipped file stays reachable for the size check"
        );
        // A path that tries to leave either tree reads nothing.
        assert!(with_mod.read("../etc/passwd").is_none());
        assert!(with_mod.read("").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The UI's art source for a shipped install: a **mod's tree first**, then the install's **loose
//! files**, then its paks.
//!
//! A retail install is not one or the other: the paks carry the UI meshes and the small font
//! sheets, and the loose `texture/` folder carries the large ones (`font_fonttable_1024_18px`,
//! `1024_24px`, the faces a window taller than 1200 pixels draws with) - they are in no pak at
//! all. Reading only the loose folder found no `mesh/ui_mainmenu_bg_*.msb`; reading only the
//! paks found no large font sheet, which broke every window above 1200 pixels tall with "font
//! sheet not found". The engine reads the loose file when there is one, and so does this.
//!
//! The mod set comes before both: its files are what a mod changed (`docs/MODS.md` §4, the later
//! mount wins), and the install's loose folder would otherwise shadow a mod's copy of the same
//! path.
//!
//! The unpacked corpus (`SPELLFORCE_CORPUS`, the lane fixtures and the golden captures) stays a
//! single folder: it is one tree, and the captures are compared against it.

use std::path::{Path, PathBuf};

use sf_io::vfs::Vfs;
use sf_ui::AssetSource;

/// The install's loose files over its mounted paks, with the run's mods over both.
pub struct InstallArt {
    root: PathBuf,
    /// The mod set's own trees, read before the install's loose folder and paks.
    mods: Vfs,
    vfs: Vfs,
    /// The pak layers one by one for [`AssetSource::copies`], the winning one first: each
    /// patch pack (newest first, ASSETS-04-PACK-13), then the shipped paks without them.
    /// Mounted on the first question only (the cursors').
    layers: std::sync::OnceLock<Vec<Vfs>>,
}

impl InstallArt {
    /// The source for `install`: its mods first, its folder read directly, its paks mounted for
    /// what the folder does not hold.
    pub fn new(install: &Path) -> Option<InstallArt> {
        let vfs = crate::play::mount_base_paks(install).ok()?;
        let set = sf_mod::ModSet::resolve(&sf_mod::mods_root(install));
        let mut mods = Vfs::new();
        for note in set.mount(&mut mods) {
            eprintln!("spellforce: mods: {note}");
        }
        Some(InstallArt {
            root: install.to_path_buf(),
            mods,
            vfs,
            layers: std::sync::OnceLock::new(),
        })
    }

    /// The pak layers, mounted once. A layer that cannot be mounted is left out.
    fn pak_layers(&self) -> &[Vfs] {
        self.layers.get_or_init(|| {
            let mut layers = Vec::new();
            for pack in sf_assets::gamedata::patch_packs(&self.root).iter().rev() {
                let mut layer = Vfs::new();
                if matches!(
                    sf_assets::gamedata::mount_root_pack(&mut layer, pack, ""),
                    Some(Ok(_))
                ) {
                    layers.push(layer);
                }
            }
            let mut base = Vfs::new();
            if sf_assets::gamedata::mount_install_unpatched(&mut base, &self.root, "").is_ok() {
                layers.push(base);
            }
            layers
        })
    }
}

impl AssetSource for InstallArt {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        // The same relative parts for all three sources: a path that tries to leave its tree
        // (`..`, an empty part) never reaches the disk.
        let parts: Vec<&str> = path
            .split('/')
            .filter(|p| !p.is_empty() && *p != "..")
            .collect();
        if parts.is_empty() {
            return None;
        }
        let clean = parts.join("/");
        if let Ok(bytes) = self.mods.read_virtual(&clean) {
            return Some(bytes);
        }
        // The install's loose folder may spell a sheet in mixed case (`texture/UI_x.tga`).
        if let Some(bytes) = sf_io::casefs::read(&self.root, &clean) {
            return Some(bytes);
        }
        self.vfs.read_virtual(&clean).ok()
    }

    fn overridden(&self, path: &str) -> bool {
        self.mods.read_virtual(path).is_ok()
    }

    fn copies(&self, path: &str) -> Vec<Vec<u8>> {
        if path.split('/').any(|p| p == "..") {
            return Vec::new();
        }
        [
            self.mods.read_virtual(path).ok(),
            sf_io::casefs::read(&self.root, path),
        ]
        .into_iter()
        .chain(
            self.pak_layers()
                .iter()
                .map(|layer| layer.read_virtual(path).ok()),
        )
        .flatten()
        .collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_loose_file_wins_over_the_paks_and_a_missing_one_reads_nothing() {
        let dir = std::env::temp_dir().join(format!("openforce-uiart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("texture")).unwrap();
        std::fs::write(dir.join("texture/loose.tga"), b"loose").unwrap();
        std::fs::create_dir_all(dir.join("pak")).unwrap();
        let source = InstallArt {
            root: dir.clone(),
            mods: Vfs::new(),
            vfs: Vfs::new(),
            layers: std::sync::OnceLock::new(),
        };
        assert_eq!(
            source.read("texture/loose.tga").as_deref(),
            Some(&b"loose"[..])
        );
        assert!(source.read("texture/absent.tga").is_none());
        // A path that tries to leave the folder reads nothing.
        assert!(source.read("../etc/passwd").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The copies of a path a patch pack replaces: every patch pack, newest first, then the base
    /// pack (ASSETS-04-PACK-13), so the cursor loader sees the shipped size under a pack.
    #[test]
    fn a_patch_pack_shows_the_copies_it_replaces() {
        let dir =
            std::env::temp_dir().join(format!("openforce-uiart-patch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("patches")).unwrap();
        let write = |path: std::path::PathBuf, bytes: &[u8]| {
            let mut pack = sf_pack::PackWriter::new();
            pack.add(sf_pack::EntryInput::new("cursor/a.tga", bytes.to_vec()));
            std::fs::write(path, pack.finish().expect("the pack writes")).unwrap();
        };
        write(dir.join(sf_assets::gamedata::BASE_PACK), b"shipped");
        write(dir.join("patches/01.ofpak"), b"older");
        write(dir.join("patches/02.ofpak"), b"newer");
        let source = InstallArt::new(&dir).expect("the source opens");
        assert_eq!(source.read("cursor/a.tga").as_deref(), Some(&b"newer"[..]));
        assert_eq!(
            source.copies("cursor/a.tga"),
            [b"newer".to_vec(), b"older".to_vec(), b"shipped".to_vec()]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A mod's UI art wins over the install's loose folder (which would otherwise shadow it) and
    /// over its paks: the mod set is the run's own (`docs/MODS.md` §4).
    #[test]
    fn a_mods_file_wins_over_the_installs_loose_folder() {
        if std::env::var_os("OPENFORCE_MODS_ROOT").is_some_and(|v| !v.is_empty()) {
            eprintln!("skipped: OPENFORCE_MODS_ROOT names another set for this run");
            return;
        }
        let dir = std::env::temp_dir().join(format!("openforce-uiart-mod-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("texture")).unwrap();
        std::fs::create_dir_all(dir.join("skin/texture")).unwrap();
        // A packed install (the setup's own layout since the 11-24 pack: `base.ofpak` beside the
        // data, no `pak/` folder). `mount_paks_with` refuses an install with neither, so the
        // fixture carries a real pack - and it holds copies of the two paths, so the read order
        // this test is about (mod, loose folder, pack) is proven over all three sources.
        let mut pack = sf_pack::PackWriter::new();
        pack.add(sf_pack::EntryInput::new(
            "texture/ui_frame.tga",
            b"pack".to_vec(),
        ));
        pack.add(sf_pack::EntryInput::new(
            "texture/only_packed.tga",
            b"pack".to_vec(),
        ));
        std::fs::write(
            dir.join(sf_assets::gamedata::BASE_PACK),
            pack.finish().expect("the base pack writes"),
        )
        .unwrap();
        // The same path in the install's loose folder and in the mod; another only in the folder.
        std::fs::write(dir.join("texture/ui_frame.tga"), b"install").unwrap();
        std::fs::write(dir.join("texture/only_loose.tga"), b"loose").unwrap();
        std::fs::write(dir.join("skin/texture/ui_frame.tga"), b"mod").unwrap();
        std::fs::write(
            dir.join("skin/sfmod.json"),
            br#"{ "id": "skin", "version": "1.0", "name": "Skin" }"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("mods.json"),
            br#"{ "mods": [ { "id": "skin", "path": "skin" } ] }"#,
        )
        .unwrap();

        let source = InstallArt::new(&dir).expect("the source opens");
        assert_eq!(
            source.read("texture/ui_frame.tga").as_deref(),
            Some(&b"mod"[..]),
            "the mod's file, not the install's loose one or its pack"
        );
        assert_eq!(
            source.read("texture/only_loose.tga").as_deref(),
            Some(&b"loose"[..]),
            "a file only the install's folder has still reads"
        );
        assert_eq!(
            source.read("texture/only_packed.tga").as_deref(),
            Some(&b"pack"[..]),
            "a file only the install's base pack has reads from it"
        );
        // A path that leaves the mod's and the install's tree reads nothing.
        assert!(source.read("../etc/passwd").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A legacy folder (the original's layout, no `sfmod.json`) is a mod too: its raw UI art
    /// wins over the install's, through the same VFS mount (MOD-02-56).
    #[test]
    fn a_legacy_folders_file_wins_over_the_installs() {
        if std::env::var_os("OPENFORCE_MODS_ROOT").is_some_and(|v| !v.is_empty()) {
            eprintln!("skipped: OPENFORCE_MODS_ROOT names another set for this run");
            return;
        }
        let dir =
            std::env::temp_dir().join(format!("openforce-uiart-legacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("texture")).unwrap();
        let mut pack = sf_pack::PackWriter::new();
        pack.add(sf_pack::EntryInput::new(
            "texture/ui_frame.tga",
            b"pack".to_vec(),
        ));
        std::fs::write(
            dir.join(sf_assets::gamedata::BASE_PACK),
            pack.finish().expect("the base pack writes"),
        )
        .unwrap();
        std::fs::write(dir.join("texture/ui_frame.tga"), b"install").unwrap();
        // The original's layout: a wrapper folder, a game folder, no manifest at all.
        let legacy = dir.join("mods/Legacy Pack/SpellForce Old 1.0/texture");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("ui_frame.tga"), b"legacy").unwrap();
        let source = InstallArt::new(&dir).expect("the source opens");
        assert_eq!(
            source.read("texture/ui_frame.tga").as_deref(),
            Some(&b"legacy"[..]),
            "the legacy folder's file, not the install's loose one or its pack"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The `hd_textures` setting (options page Video, row "HD textures"; ASSETS-02-CURATED): whether
//! the art prefers the upscaled textures of the game folder's `textures_hd` over the converted
//! and the original ones. The key is `[Graphic] HdTextures`, on by default; with no HD folder the
//! art behaves as if it were off. The art reads it when a map's art is opened.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// The scenario's override (`set hdtextures on|off`): `None` reads the file. Set once at start,
/// before any map's art is opened.
static FORCED: Mutex<Option<bool>> = Mutex::new(None);

/// Force the setting for the scenario run (`None`: the settings file decides).
pub fn force(on: Option<bool>) {
    if let Ok(mut forced) = FORCED.lock() {
        *forced = on;
    }
}

/// The setting's value in `settings` (on when the file does not say), unless a scenario forced it.
pub(crate) fn enabled(settings: &sf_ui::Settings) -> bool {
    if let Ok(forced) = FORCED.lock() {
        if let Some(on) = *forced {
            return on;
        }
    }
    sf_ui::options_levels::Graphics::of(settings).hd_textures
}

/// The setting as the UI's art loaders read it: a screen's loader is built without the settings
/// at hand, some on a worker thread.
static UI: AtomicBool = AtomicBool::new(false);

/// Tell the UI's art loaders what `settings` ask for.
pub(super) fn note(settings: &sf_ui::Settings) {
    UI.store(enabled(settings), Ordering::Relaxed);
}

/// Hand the setting to freshly opened art.
pub(super) fn apply(art: &sf_render::Art, settings: &sf_ui::Settings) {
    note(settings);
    art.set_hd_textures(enabled(settings));
}

/// The upscaled UI sheets behind the screens' skin quads (ASSETS-02-1): the HD
/// folder's copy while the setting is on.
pub(super) fn ui_sheets() -> sf_ui::HdSheets {
    Box::new(|stem| {
        if !UI.load(Ordering::Relaxed) {
            return None;
        }
        // The folder's listing, read once per set of asset layers.
        static FOLDER: Mutex<Option<(u64, sf_render::curated::CuratedTextures)>> = Mutex::new(None);
        let generation = sf_assets::gamedata::layers_generation();
        let mut folder = FOLDER.lock().ok()?;
        if folder.as_ref().is_none_or(|(g, _)| *g != generation) {
            let mut fresh = sf_render::curated::CuratedTextures::from_environment();
            fresh.set_hd(true);
            *folder = Some((generation, fresh));
        }
        let (_, folder) = folder.as_ref()?;
        sheet_bytes(folder, stem)
    })
}

/// The HD copy of the sheet `stem` as the curated lookup finds it, which is the order
/// `Art::texture` reads in: the mods' asset layers, then `patches/*.ofpak`, then the folder's
/// own files and packs. `None` for a sheet with no HD copy; never the converted tier.
fn sheet_bytes(folder: &sf_render::curated::CuratedTextures, stem: &str) -> Option<Vec<u8>> {
    match folder.path_of(stem)? {
        (path, sf_render::curated::Source::Hd) => folder.read_file(&path).ok(),
        _ => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn pack(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut writer = sf_pack::PackWriter::new();
        for (name, body) in entries {
            writer.add(sf_pack::EntryInput::new(*name, body.as_bytes().to_vec()));
        }
        writer.finish().unwrap()
    }

    /// A mod's asset layer holding one HD sheet.
    #[derive(Debug)]
    struct Layer;

    impl sf_assets::gamedata::FileSource for Layer {
        fn read(&self, name: &str) -> Option<Vec<u8>> {
            self.contains(name).then(|| b"mod".to_vec())
        }
        fn contains(&self, name: &str) -> bool {
            name == "textures_hd/ui_hdtex26_modded.ktx2"
        }
        fn names_under(&self, prefix: &str) -> Vec<String> {
            let name = "textures_hd/ui_hdtex26_modded.ktx2";
            name.starts_with(prefix)
                .then(|| name.to_string())
                .into_iter()
                .collect()
        }
        fn describe(&self) -> String {
            "test layer".to_string()
        }
    }

    #[test]
    fn a_ui_sheet_comes_from_a_mod_then_a_patch_then_the_folder_pack() {
        let root = std::env::temp_dir().join(format!("of-hdtex26-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("patches")).unwrap();
        let both = [
            ("textures_hd/ui_hdtex26_modded.ktx2", "folder"),
            ("textures_hd/ui_hdtex26_patched.ktx2", "folder"),
        ];
        let mut folder_pack: Vec<(&str, &str)> = both.to_vec();
        folder_pack.push(("textures_hd/ui_hdtex26_plain.ktx2", "folder"));
        std::fs::write(root.join("textures_hd.ofpak"), pack(&folder_pack)).unwrap();
        let patch = [
            ("textures_hd/ui_hdtex26_modded.ktx2", "patch"),
            ("textures_hd/ui_hdtex26_patched.ktx2", "patch"),
        ];
        std::fs::write(root.join("patches/ui.ofpak"), pack(&patch)).unwrap();
        let before = sf_assets::gamedata::layers();
        sf_assets::gamedata::set_layers(vec![std::sync::Arc::new(Layer)]);
        let mut folder =
            sf_render::curated::CuratedTextures::at(Some(sf_assets::GamedataDir::at(&root)));
        sf_assets::gamedata::set_layers(before);
        folder.set_hd(true);
        let from = |stem: &str| sheet_bytes(&folder, stem);
        assert_eq!(from("ui_hdtex26_modded").as_deref(), Some(&b"mod"[..]));
        assert_eq!(from("ui_hdtex26_patched").as_deref(), Some(&b"patch"[..]));
        assert_eq!(from("ui_hdtex26_plain").as_deref(), Some(&b"folder"[..]));
        assert_eq!(from("ui_hdtex26_absent"), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn on_by_default_and_off_when_the_file_says_so() {
        assert!(enabled(&sf_ui::Settings::from_text("")));
        assert!(enabled(&sf_ui::Settings::from_text(
            "Graphic.HdTextures=1\n"
        )));
        assert!(!enabled(&sf_ui::Settings::from_text(
            "Graphic.HdTextures=0\n"
        )));
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The Mods page (MOD-OPT-01): the active mods and the options their `sfmod.json` offers, opened
//! by the Mods button of the settings page (main menu or game), edited on a screen of its own
//! and stored as `Mods.<id>.<key>` in the settings file.

use super::*;
use sf_ui::modspage::{ModsEntry, ModsEvent, ModsPanel, OptionRow, RowKind};
use sf_ui::options_mods::{OptionSpec, SectionSpec};

/// A planned mod's manifest, read through [`sf_mod::ModFiles`] so a folder and an `.ofpak` package
/// answer alike (MOD-OPT-01). The setup installs the restored-content mod as
/// `<install>/mods/restored-content.ofpak`; reading `<directory>/sfmod.json` directly found no
/// manifest for a package, so its options were invisible in the settings. `ModFiles::open` reads
/// the package's index, not its payload, so this is cheap.
fn mod_manifest(directory: &std::path::Path) -> Option<sf_mod::ModManifest> {
    sf_mod::ModFiles::open(directory)
        .ok()
        .and_then(|files| files.manifest().ok().flatten())
}

/// Whether any active mod of the install offers an option (the settings page's Mods tab then lists
/// its rows; MOD-OPT-01).
pub(super) fn install_offers_mod_options(install: &std::path::Path) -> bool {
    let root = sf_mod::mods_root(install);
    let Ok(Ok(plan)) = sf_mod::LoadPlan::build(&root) else {
        return false;
    };
    plan.mods
        .iter()
        .any(|m| mod_manifest(&m.directory).is_some_and(|man| !man.options.is_empty()))
}

/// The name the Mods page shows for a planned mod. When the mods folder holds another copy of
/// the same id (the editor's folder beside the published `.ofpak`), exactly one is mounted
/// (`sf_mod::Inventory`) and the title says which copy is not used.
fn mod_title(inventory: &sf_mod::Inventory, m: &sf_mod::PlannedMod) -> String {
    let shadowed = inventory
        .get(&m.id)
        .map(|e| e.shadowed.as_slice())
        .unwrap_or_default();
    match shadowed.first() {
        Some(other) => format!(
            "{} ({} is not used)",
            m.name,
            other
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| other.display().to_string())
        ),
        None => m.name.clone(),
    }
}

/// The page: its widget tree keeps the drawn picture (UI-TREE-12).
pub(super) struct ModsUi {
    pub(super) panel: ModsPanel,
}

impl Shell {
    /// The mounted mod sources, for the scenario probe: `(id, path under the mods root, is a
    /// package)` in load order. The merge (`sf_mod::Inventory`) already dropped every second
    /// copy of an id, so the list has exactly one entry per mod id.
    pub(crate) fn mod_sources_probe(&self) -> Vec<(String, String, bool)> {
        let root = sf_mod::mods_root(&self.options.install);
        let inventory = sf_mod::Inventory::read(&root).unwrap_or_default();
        inventory
            .entries
            .iter()
            .map(|e| {
                let path = e
                    .path
                    .strip_prefix(&root)
                    .unwrap_or(&e.path)
                    .to_string_lossy()
                    .replace('\\', "/");
                (e.id.clone(), path, e.package)
            })
            .collect()
    }

    /// The active mods as the settings' Mods tab shows them: one section per mod, in load order,
    /// with its name, version and one option per row (a one-line label and the description its
    /// tooltip shows; MOD-OPT-01).
    pub(super) fn mod_sections(&self) -> Vec<SectionSpec> {
        let root = sf_mod::mods_root(&self.options.install);
        let Ok(Ok(plan)) = sf_mod::LoadPlan::build(&root) else {
            return Vec::new();
        };
        let inventory = sf_mod::Inventory::read(&root).unwrap_or_default();
        plan.mods
            .iter()
            .map(|m| SectionSpec {
                id: m.id.clone(),
                name: mod_title(&inventory, m),
                version: m.version.to_string(),
                options: mod_manifest(&m.directory)
                    .map(|man| man.options)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|o| {
                        let (_section, key) = o.setting_key(&m.id);
                        let kind = match &o.kind {
                            sf_mod::OptionKind::Bool => RowKind::Bool,
                            sf_mod::OptionKind::Int { min, max } => RowKind::Int {
                                min: *min,
                                max: *max,
                            },
                            sf_mod::OptionKind::Choice(c) => RowKind::Choice(c.clone()),
                        };
                        OptionSpec {
                            key,
                            label: o.label.clone(),
                            description: o.description.clone(),
                            kind,
                            default: o.default,
                        }
                    })
                    .collect(),
            })
            .collect()
    }

    /// The active mods with their options and the values now stored, in load order.
    pub(crate) fn mod_entries(&self) -> Vec<ModsEntry> {
        let root = sf_mod::mods_root(&self.options.install);
        let Ok(Ok(plan)) = sf_mod::LoadPlan::build(&root) else {
            return Vec::new();
        };
        let inventory = sf_mod::Inventory::read(&root).unwrap_or_default();
        plan.mods
            .iter()
            .map(|m| {
                let manifest = mod_manifest(&m.directory);
                let options = manifest
                    .map(|man| man.options)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|o| {
                        let (section, key) = o.setting_key(&m.id);
                        let value = o.clamp(self.settings.int(section, &key, o.default));
                        let kind = match &o.kind {
                            sf_mod::OptionKind::Bool => RowKind::Bool,
                            sf_mod::OptionKind::Int { min, max } => RowKind::Int {
                                min: *min,
                                max: *max,
                            },
                            sf_mod::OptionKind::Choice(c) => RowKind::Choice(c.clone()),
                        };
                        OptionRow {
                            key,
                            label: o.label.clone(),
                            kind,
                            value,
                            default: o.default,
                        }
                    })
                    .collect();
                ModsEntry {
                    id: m.id.clone(),
                    name: mod_title(&inventory, m),
                    version: m.version.to_string(),
                    options,
                }
            })
            .collect()
    }

    /// The ids of the active mods that count towards the set's identity under the values now in
    /// the settings file (not the boot snapshot, so a value switched on the Mods tab counts at
    /// once). A scenario probe uses it to show that a switch set on the page makes a packaged mod
    /// count (MOD-OPT-01).
    pub(crate) fn mods_counted_ids(&self) -> Vec<String> {
        let mut set = sf_mod::ModSet::resolve(&sf_mod::mods_root(&self.options.install));
        for (key, value) in super::settings::stored_mod_options(&self.settings.to_text()) {
            if let Some((id, option)) = key.split_once('.') {
                set = set.with_option(id, option, value);
            }
        }
        set.counted_ids()
    }

    /// The settings page's Mods button: show the page; closing it returns to where it came from.
    pub(super) fn open_mods(&mut self) {
        let entries = self.mod_entries();
        let mut loader = self.asset_loader();
        match ModsPanel::new(&mut loader, entries) {
            Ok(panel) => {
                self.mods_return = self.phase;
                self.mods_ui = Some(ModsUi { panel });
                self.enter(Phase::Mods);
            }
            Err(e) => self.note(format!("cannot build the Mods page: {e}")),
        }
    }

    /// The page as a window-sized image.
    pub(super) fn mods_image(
        &mut self,
        view: Viewport,
    ) -> R<std::sync::Arc<sf_render::gpu::Frame>> {
        let Some((_, fonts)) = self.ui_fonts.as_ref() else {
            return Err(err(ErrorKind::Schema, "no screen fonts"));
        };
        let Some(ui) = self.mods_ui.as_mut() else {
            return Err(err(ErrorKind::Schema, "no Mods page"));
        };
        ui.panel.image(fonts, view)
    }

    pub(super) fn mods_pointer(&mut self, viewport: (u32, u32), pressed: Option<bool>) {
        let view = Viewport::new(viewport.0.max(1), viewport.1.max(1));
        let (x, y) = view
            .to_canvas(self.cursor.0 as i32, self.cursor.1 as i32)
            .unwrap_or((-1, -1));
        let mut event = None;
        if let Some(ui) = self.mods_ui.as_mut() {
            event = ui.panel.pointer(x, y, pressed);
        }
        self.mods_event(event);
    }

    pub(super) fn mods_key(&mut self, key: LiveKey) {
        let event = match key {
            LiveKey::Escape => self.mods_ui.as_mut().and_then(|ui| ui.panel.key(false)),
            LiveKey::Enter => self.mods_ui.as_mut().and_then(|ui| ui.panel.key(true)),
            _ => None,
        };
        self.mods_event(event);
    }

    pub(super) fn mods_wheel(&mut self, notches: f32) {
        if let Some(ui) = self.mods_ui.as_mut() {
            ui.panel.wheel(-(notches.round() as i32));
        }
    }

    fn mods_event(&mut self, event: Option<ModsEvent>) {
        let Some(event) = event else {
            return;
        };
        if let ModsEvent::Accepted(values) = event {
            let mut settings = self.settings.clone();
            for (key, value) in values {
                settings.set("Mods", &key, value);
            }
            self.note("mods: options accepted");
            self.accept_settings(settings);
        }
        self.mods_ui = None;
        self.enter(self.mods_return);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// Generate the scenario fixture (`modload50.scn` points OPENFORCE_MODS_ROOT at it). The
    /// editable folder and the published package carry one id; neither is in the list. Run
    /// before the scenario: `cargo test -p openforce --bin openforce generate_modload50_fixture
    /// -- --ignored`.
    #[test]
    #[ignore = "generator: writes target/modload50/modroot for the scenario"]
    fn generate_modload50_fixture() {
        let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/modload50/modroot");
        let _ = std::fs::remove_dir_all(&out);
        // The editable folder: version 2, one bool option, a text correction of the main
        // menu's label.
        let folder = out.join("mods").join("editor-mod");
        std::fs::create_dir_all(folder.join("ui/text")).unwrap();
        std::fs::create_dir_all(folder.join("data")).unwrap();
        std::fs::write(folder.join("data/2002.json"), br#"{ "rows": [] }"#).unwrap();
        std::fs::write(
            folder.join("sfmod.json"),
            br#"{ "id": "modload50", "name": "Modload test", "version": "2.0",
                  "options": [ { "key": "folder-copy", "label": "Folder copy", "kind": "bool" } ] }"#,
        )
        .unwrap();
        std::fs::write(
            folder.join("ui/text/own_text.json"),
            br#"{ "format": 1, "texts": { "Custom Campaigns": { "eng": "Custom Campaigns (mod)" } } }"#,
        )
        .unwrap();
        // The published package of the same id: version 1, another option, another correction.
        // It must not be mounted (the folder wins) and not load twice.
        let packed = out.join("mods").join("modload50.ofpak");
        let bytes = sf_mod::package::build(
            "modload50",
            "1.0",
            None,
            vec![
                (
                    "sfmod.json".to_string(),
                    br#"{ "id": "modload50", "name": "Modload test", "version": "1.0",
                          "options": [ { "key": "packed-copy", "label": "Packed copy", "kind": "bool" } ] }"#
                        .to_vec(),
                ),
                (
                    "ui/text/own_text.json".to_string(),
                    br#"{ "format": 1, "texts": { "Custom Campaigns": { "eng": "Custom Campaigns (pack)" } } }"#
                        .to_vec(),
                ),
            ],
        )
        .unwrap();
        std::fs::write(&packed, bytes).unwrap();
        // Neither is listed: the folder loads by itself and the package stays unmounted.
        std::fs::write(out.join("mods.json"), br#"{ "mods": [] }"#).unwrap();
        println!("wrote {}", out.display());
    }

    /// The Mods button (the page) is offered exactly when an active mod has options - an
    /// unpacked folder mod included.
    #[test]
    fn a_folder_mod_with_options_offers_the_mods_button() {
        let root = std::env::temp_dir().join(format!("openforce-modsbtn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let plain = root.join("mods").join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        std::fs::write(plain.join("sfmod.json"), br#"{ "id": "plain" }"#).unwrap();
        assert!(!install_offers_mod_options(&root), "no options, no button");
        let with = root.join("mods").join("editor-mod");
        std::fs::create_dir_all(&with).unwrap();
        std::fs::write(
            with.join("sfmod.json"),
            br#"{ "id": "with", "options": [ { "key": "a", "label": "A" } ] }"#,
        )
        .unwrap();
        assert!(install_offers_mod_options(&root), "the folder's options");
        let _ = std::fs::remove_dir_all(&root);
    }
}

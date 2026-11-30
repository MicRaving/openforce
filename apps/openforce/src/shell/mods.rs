// SPDX-License-Identifier: GPL-3.0-or-later
//! The Mods page (MOD-OPT-01): the active mods and the options their `sfmod.json` offers, opened
//! by the Mods button of the settings page (main menu or game), edited on a screen of its own
//! and stored as `Mods.<id>.<key>` in the settings file.

use super::*;
use sf_ui::modspage::{ModsEntry, ModsEvent, ModsPanel, OptionRow, RowKind};

/// Whether any active mod of the install offers an option (the settings page then shows its Mods
/// button).
pub(super) fn install_offers_mod_options(install: &std::path::Path) -> bool {
    let root = sf_mod::mods_root(install);
    let Ok(Ok(plan)) = sf_mod::LoadPlan::build(&root) else {
        return false;
    };
    plan.mods.iter().any(|m| {
        sf_mod::ModManifest::load(&m.directory)
            .ok()
            .flatten()
            .is_some_and(|man| !man.options.is_empty())
    })
}

/// The page: its widget tree keeps the drawn picture (UI-TREE-12).
pub(super) struct ModsUi {
    pub(super) panel: ModsPanel,
}

impl Shell {
    /// The active mods with their options and the values now stored, in load order.
    pub(super) fn mod_entries(&self) -> Vec<ModsEntry> {
        let root = sf_mod::mods_root(&self.options.install);
        let Ok(Ok(plan)) = sf_mod::LoadPlan::build(&root) else {
            return Vec::new();
        };
        plan.mods
            .iter()
            .map(|m| {
                let manifest = sf_mod::ModManifest::load(&m.directory).ok().flatten();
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
                    name: m.name.clone(),
                    version: m.version.to_string(),
                    options,
                }
            })
            .collect()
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

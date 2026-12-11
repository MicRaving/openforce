// SPDX-License-Identifier: GPL-3.0-or-later
//! The package panel: check, export and install, drawn with egui (M-E9).
//!
//! The panel never writes until the author presses Export or Install. Check only reads. Export
//! refuses while the check has an error, and runs the check again itself, so a stale panel
//! cannot ship a broken package.

use std::path::{Path, PathBuf};

use egui::RichText;

use super::export::{default_out_dir, export, publish, publish_target, Exported};
use super::install::{install, install_campaign, Installed};
use super::validate::{validate, Report, Severity};
use crate::campaign::manifest::{Manifest, MANIFEST_NAME};

/// The panel's state: the mods folder it checks against, its text fields, the last check and the
/// last result.
#[derive(Clone, Debug, Default)]
pub struct PackageState {
    /// The folder with `mods.json` (the game's mount root), for the conflict check, as typed.
    /// Empty: no conflict check.
    mods_root_text: String,
    /// The output folder field; empty means the default ([`default_out_dir`]).
    out_dir_text: String,
    /// The package file to install.
    install_file_text: String,
    /// The mods folder to install into (the player's, explicitly).
    install_dir_text: String,
    /// The last check, and the project it was for.
    report: Option<(PathBuf, Report)>,
    /// The last export, when one succeeded.
    exported: Option<Exported>,
    /// A publish that would replace the mod's previous package: the target waiting for the
    /// confirmation click.
    publish_confirm: Option<PathBuf>,
    /// The last publish into the game's mods folder, when one succeeded.
    published: Option<Exported>,
    /// The last install, when one succeeded.
    installed: Option<Installed>,
    /// The Custom Campaigns folder a campaign package is copied into, as
    /// typed. Empty: the game's own (`Documents\OpenForce\campaigns`).
    campaigns_dir_text: String,
    /// The campaign manifest's fields (`campaign.json` in the mod folder), as typed.
    campaign: CampaignFields,
    /// The project the campaign fields were last read for.
    campaign_for: Option<PathBuf>,
    /// The last message: an error or a success, in words.
    message: Option<(bool, String)>,
}

/// The campaign manifest's text fields.
#[derive(Clone, Debug, Default)]
struct CampaignFields {
    name: String,
    author: String,
    description: String,
    folder: String,
    start_map: String,
}

impl PackageState {
    /// A fresh state with nothing checked.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the mods folder the conflict check reads (`None` clears it).
    pub fn set_mods_root(&mut self, root: Option<PathBuf>) {
        self.mods_root_text = root
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
    }

    /// Whether a mods folder is set (typed or given).
    pub fn has_mods_root(&self) -> bool {
        !self.mods_root_text.trim().is_empty()
    }

    /// The mods folder the check uses, from the field (an empty field is `None`).
    fn mods_root(&self) -> Option<PathBuf> {
        let text = self.mods_root_text.trim();
        if text.is_empty() {
            None
        } else {
            Some(PathBuf::from(text))
        }
    }

    /// Run the check for a project and keep its report.
    fn check(&mut self, project: &Path) {
        let root = self.mods_root();
        let report = validate(project, root.as_deref());
        let (errors, warnings) = (
            report.count(Severity::Error),
            report.count(Severity::Warning),
        );
        self.message = Some((
            errors > 0,
            format!("check: {errors} error(s), {warnings} warning(s)"),
        ));
        self.report = Some((project.to_path_buf(), report));
    }

    /// Export the project into the output folder (the default when the field is empty).
    fn export(&mut self, project: &Path) {
        let out = if self.out_dir_text.trim().is_empty() {
            default_out_dir(project)
        } else {
            PathBuf::from(self.out_dir_text.trim())
        };
        let root = self.mods_root();
        match export(project, &out, root.as_deref()) {
            Ok(done) => {
                self.message = Some((
                    false,
                    format!(
                        "exported {} files ({} bytes) to {}",
                        done.files,
                        done.bytes,
                        done.path.display()
                    ),
                ));
                self.exported = Some(done);
            }
            Err(e) => {
                self.message = Some((true, e));
                self.exported = None;
            }
        }
    }

    /// Publish the project's package into the game's mods folder (`<id>.ofpak`), replacing the
    /// mod's own previous package when it is there.
    fn publish(&mut self, project: &Path, mods_dir: &Path) {
        self.publish_confirm = None;
        let root = self.mods_root();
        match publish(project, mods_dir, root.as_deref()) {
            Ok(done) => {
                self.message = Some((
                    false,
                    format!(
                        "published {} files ({} bytes) to {}",
                        done.files,
                        done.package_bytes,
                        done.path.display()
                    ),
                ));
                self.published = Some(done);
            }
            Err(e) => {
                self.message = Some((true, e));
                self.published = None;
            }
        }
    }

    /// Read `campaign.json` of the project's folder into the fields, once per project.
    fn load_campaign(&mut self, project: &Path) {
        if self.campaign_for.as_deref() == Some(project) {
            return;
        }
        self.campaign_for = Some(project.to_path_buf());
        self.campaign = CampaignFields::default();
        let dir = super::validate::project_dir(project);
        if let Ok(bytes) = std::fs::read(dir.join(MANIFEST_NAME)) {
            if let Ok(def) = sf_mod::campaign::parse_manifest(&bytes) {
                self.campaign = CampaignFields {
                    name: def.name,
                    author: def.author,
                    description: def.description,
                    folder: def.campaign_folder,
                    start_map: def.start_map,
                };
            }
        }
    }

    /// Write `campaign.json` into the project's folder from the fields.
    fn write_campaign(&mut self, project: &Path) {
        let manifest = Manifest {
            name: self.campaign.name.trim().to_string(),
            author: self.campaign.author.trim().to_string(),
            description: self.campaign.description.trim().to_string(),
            campaign_folder: self.campaign.folder.trim().to_string(),
            start_map: self.campaign.start_map.trim().to_string(),
            avatar_type: None,
        };
        let dir = super::validate::project_dir(project);
        self.message = Some(match manifest.write(&dir) {
            Ok(path) => (false, format!("wrote {}", path.display())),
            Err(e) => (true, e),
        });
    }

    /// Install the package named in the field into the mods folder named in the other field.
    fn install(&mut self) {
        let file = self.install_file_text.trim();
        let dir = self.install_dir_text.trim();
        if file.is_empty() || dir.is_empty() {
            self.message = Some((true, "choose a package file and a mods folder".to_string()));
            return;
        }
        match install(Path::new(file), Path::new(dir)) {
            Ok(done) => {
                let mut text = format!(
                    "installed {} {} ({} files) as {}",
                    done.mod_id,
                    done.version,
                    done.files,
                    done.path.display()
                );
                // A campaign's pack is copied where the Custom Campaigns screen looks.
                let campaigns = match self.campaigns_dir_text.trim() {
                    "" => sf_mod::default_openforce_dir(),
                    typed => Some(PathBuf::from(typed)),
                };
                let mut failed = false;
                if let Some(campaigns) = campaigns {
                    match install_campaign(Path::new(file), &campaigns) {
                        Ok(Some(c)) => text.push_str(&format!(
                            "; campaign pack copied to {} ({} files)",
                            c.dir.display(),
                            c.files
                        )),
                        Ok(None) => {}
                        Err(e) => {
                            failed = true;
                            text.push_str(&format!("; the campaign pack was not installed: {e}"));
                        }
                    }
                }
                self.message = Some((failed, text));
                self.installed = Some(done);
            }
            Err(e) => {
                self.message = Some((true, e));
                self.installed = None;
            }
        }
    }
}

/// Draw the package panel for a project (`project` is the `.sfedit` file). `mods_dir` is the
/// game's mods folder (`<mods root>\mods`) when the editor knows an install: the publish target.
pub fn show(ui: &mut egui::Ui, state: &mut PackageState, project: &Path, mods_dir: Option<&Path>) {
    state.load_campaign(project);
    ui.heading("Package and publish");
    ui.label(
        RichText::new(project.display().to_string())
            .monospace()
            .weak(),
    );
    ui.horizontal(|ui| {
        ui.label("Mods folder (for the conflict check):");
        crate::ui::dialog::path_row(
            ui,
            &mut state.mods_root_text,
            "the folder with mods.json",
            360.0,
            crate::ui::dialog::Pick::Folder,
        );
    });
    ui.horizontal(|ui| {
        ui.label("Output folder:");
        crate::ui::dialog::path_row(
            ui,
            &mut state.out_dir_text,
            "empty = dist\\ beside the project, or target\\editor-out in the repo",
            360.0,
            crate::ui::dialog::Pick::Folder,
        );
    });
    let blocked = state
        .report
        .as_ref()
        .is_some_and(|(p, r)| p == project && r.blocks_export());
    ui.horizontal(|ui| {
        if ui.button("Check").clicked() {
            state.check(project);
        }
        let can_export = !blocked;
        if ui
            .add_enabled(can_export, egui::Button::new("Export .ofpak"))
            .on_disabled_hover_text("the check has errors; fix them and check again")
            .clicked()
        {
            state.export(project);
        }
    });

    // Publishing: the package the game loads, in its own mods folder, under the manifest's id
    // (the same id the editable folder carries, so one mod never loads twice).
    ui.separator();
    ui.heading("Publish into the game");
    match mods_dir {
        Some(mods) => match publish_target(project, mods) {
            Ok(target) => {
                ui.label(format!("Writes {}", target.display()));
                ui.label(
                    RichText::new(
                        "The game loads it at its next start. While the editable folder of this \
                         mod exists under mods\\, the game uses that folder copy instead of the \
                         package.",
                    )
                    .small()
                    .weak(),
                );
                let confirming = state.publish_confirm.as_deref() == Some(target.as_path());
                ui.horizontal(|ui| {
                    if confirming {
                        ui.colored_label(
                            crate::ui::style::EMBER_FORGE.warn,
                            "This replaces the mod's previous package.",
                        );
                        if ui.button("Replace").clicked() {
                            state.publish(project, mods);
                        }
                        if ui.button("Cancel").clicked() {
                            state.publish_confirm = None;
                        }
                    } else if ui.button("Publish").clicked() {
                        if target.exists() {
                            // The mod's own earlier package: ask once, then replace it.
                            state.publish_confirm = Some(target.clone());
                        } else {
                            state.publish(project, mods);
                        }
                    }
                });
            }
            Err(e) => {
                ui.colored_label(crate::ui::style::EMBER_FORGE.error, e);
            }
        },
        None => {
            ui.label(
                RichText::new(
                    "No game folder is known: choose one in Settings to publish into its mods \
                     folder.",
                )
                .weak(),
            );
        }
    }

    if let Some((_, report)) = state.report.as_ref() {
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt("package-findings")
            .max_height(260.0)
            .show(ui, |ui| {
                if report.findings.is_empty() {
                    ui.label("No findings: the mod is ready to export.");
                }
                for finding in &report.findings {
                    let color = match finding.severity {
                        Severity::Error => crate::ui::style::EMBER_FORGE.error,
                        Severity::Warning => crate::ui::style::EMBER_FORGE.warn,
                        Severity::Info => crate::ui::style::EMBER_FORGE.blue,
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(color, finding.severity.label());
                        ui.label(RichText::new(&finding.subject).monospace());
                        ui.label(&finding.message);
                    });
                }
            });
    }

    ui.separator();
    egui::CollapsingHeader::new("Campaign (listed in Custom Campaigns)")
        .id_salt("package-campaign")
        .show(ui, |ui| {
            ui.label("Fill this in when the mod adds maps to a campaign of its own. It writes campaign.json in the mod folder; the maps go in map\\<folder>\\.");
            egui::Grid::new("package-campaign-fields").num_columns(2).show(ui, |ui| {
                for (label, field) in [
                    ("Name", &mut state.campaign.name),
                    ("Author", &mut state.campaign.author),
                    ("Description", &mut state.campaign.description),
                    ("Map folder", &mut state.campaign.folder),
                    ("First map", &mut state.campaign.start_map),
                ] {
                    ui.label(label);
                    ui.add(crate::ui::widgets::line_edit(field).desired_width(360.0));
                    ui.end_row();
                }
            });
            if ui.button("Write campaign.json").clicked() {
                state.write_campaign(project);
            }
        });

    ui.separator();
    ui.heading("Install a package");
    ui.horizontal(|ui| {
        ui.label("Package (.ofpak):");
        crate::ui::dialog::path_row(
            ui,
            &mut state.install_file_text,
            "the .ofpak file",
            360.0,
            crate::ui::dialog::Pick::File(crate::ui::dialog::PACKAGES),
        );
    });
    ui.horizontal(|ui| {
        ui.label("Into mods folder:");
        crate::ui::dialog::path_row(
            ui,
            &mut state.install_dir_text,
            "the folder with mods.json",
            360.0,
            crate::ui::dialog::Pick::Folder,
        );
        if ui.button("Install").clicked() {
            state.install();
        }
    });
    ui.horizontal(|ui| {
        ui.label("Campaign maps into:");
        crate::ui::dialog::path_row(
            ui,
            &mut state.campaigns_dir_text,
            "empty = Documents\\OpenForce\\campaigns",
            360.0,
            crate::ui::dialog::Pick::Folder,
        );
    });

    if let Some((failed, text)) = state.message.as_ref() {
        ui.add_space(4.0);
        let color = if *failed {
            crate::ui::style::EMBER_FORGE.error
        } else {
            crate::ui::style::EMBER_FORGE.ok
        };
        ui.colored_label(color, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The panel draws headless over a fresh state, with a mods folder and a message set, twice.
    #[test]
    fn the_panel_draws_headless() {
        let mut state = PackageState::new();
        state.set_mods_root(Some(PathBuf::from("target/none")));
        state.message = Some((true, "check: 1 error(s), 0 warning(s)".to_string()));
        let context = egui::Context::default();
        for _ in 0..2 {
            let mut output = context.run_ui(egui::RawInput::default(), |ui| {
                show(ui, &mut state, Path::new("target/none/demo.sfedit"), None);
            });
            output.textures_delta.clear();
        }
    }
}

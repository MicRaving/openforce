// SPDX-License-Identifier: GPL-3.0-or-later
//! The Details panel (plan §9.1.3): everything the index says about one mod, shown as plain
//! text - summary, description, authors, licence, tags, size, the releases with their
//! changelog and yanks, dependencies with their installed state, conflicts with installed
//! mods, the compat verdict and reasons, the author key fingerprint, the hosts the files come
//! from - and the one line that matters before installing: "hot" (appears in the running game
//! without a restart) or "restart needed". The index's `hot` is a hint; the local
//! classification decides.

use sf_mod::ModVersion;
use sf_modrepo::index::{ModEntry, Release};

use crate::hdassets;
use crate::repo::{Action, Shared};

/// The Details panel's state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Details {
    pub id: String,
    /// The release the player chose (the newest when `None`).
    pub chosen: Option<ModVersion>,
}

impl Details {
    pub fn open(&mut self, id: String) {
        if self.id != id {
            self.chosen = None;
        }
        self.id = id;
    }

    pub fn close(&mut self) {
        self.id.clear();
        self.chosen = None;
    }

    /// The entry the panel shows.
    pub fn entry<'a>(&self, shared: &'a Shared<'_>) -> Option<&'a ModEntry> {
        if self.id.is_empty() {
            return None;
        }
        shared
            .indexes
            .iter()
            .find_map(|index| index.mod_by_id(&self.id))
    }

    /// The release shown: the chosen one, else the newest.
    pub fn release<'a>(&self, entry: &'a ModEntry) -> Option<&'a Release> {
        match &self.chosen {
            Some(version) => entry.release(version),
            None => entry.latest(),
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, shared: &Shared<'_>) -> Option<Action> {
        let entry = self.entry(shared).cloned()?;
        let mut action = None;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(&entry.name).heading());
                ui.label(egui::RichText::new(&self.id).weak());
                if ui.small_button("Close").clicked() {
                    self.close();
                }
            });
            let Some(release) = self.release(&entry).cloned() else {
                ui.label("This mod lists no release.");
                return;
            };
            ui.label(egui::RichText::new(&entry.summary).italics());
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("by {}", entry.authors.join(", ")));
                ui.label(egui::RichText::new(&entry.licence).small().weak());
                for tag in &entry.tags {
                    ui.label(egui::RichText::new(tag).small().weak());
                }
                ui.label(
                    egui::RichText::new(crate::launcher::size_words(release.size))
                        .small()
                        .weak(),
                );
            });
            egui::ScrollArea::vertical()
                .id_salt("repo-details")
                .max_height(180.0)
                .show(ui, |ui| {
                    ui.label(&entry.description);
                });
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("repo-release")
                    .selected_text(format!("release {}", release.version))
                    .show_ui(ui, |ui| {
                        for release in &entry.releases {
                            let label = match &release.yanked {
                                Some(yank) => match &yank.reason {
                                    Some(reason) if !reason.is_empty() => {
                                        format!("{} (yanked: {reason})", release.version)
                                    }
                                    _ => format!("{} (yanked)", release.version),
                                },
                                None => release.version.to_string(),
                            };
                            ui.selectable_value(&mut self.chosen, Some(release.version), label);
                        }
                    });
                ui.label(
                    egui::RichText::new(format!("published {}", release.published.to_text()))
                        .small()
                        .weak(),
                );
            });
            if let Some(changelog) = &release.changelog {
                ui.label(egui::RichText::new(changelog).small());
            }
            if let Some(compat) = &release.compat {
                let tone = if compat.verdict == "Incompatible" {
                    ui.visuals().warn_fg_color
                } else {
                    ui.visuals().weak_text_color()
                };
                ui.label(
                    egui::RichText::new(format!(
                        "compatibility: {} (checked with {})",
                        compat.verdict, compat.checked_with
                    ))
                    .small()
                    .color(tone),
                );
            }
            for depends in &release.depends {
                let installed = shared.installed_version(&depends.id);
                ui.label(
                    egui::RichText::new(match installed {
                        Some(version) => {
                            format!("needs {} (installed: {version})", depends.id)
                        }
                        None => format!("needs {} (not installed)", depends.id),
                    })
                    .small(),
                );
            }
            for conflict in &release.conflicts {
                if shared.present.contains(&conflict.id) {
                    ui.label(
                        egui::RichText::new(format!(
                            "conflicts with {} (installed): {}",
                            conflict.id,
                            conflict.reason.as_deref().unwrap_or("another mod")
                        ))
                        .small()
                        .color(ui.visuals().warn_fg_color),
                    );
                }
            }
            let key = entry.author_keys.first().cloned().unwrap_or_default();
            ui.label(
                egui::RichText::new(format!("author key {key}"))
                    .small()
                    .weak(),
            );
            if let Some(home) = &entry.homepage {
                if ui.link(home).clicked() {
                    hdassets::open_url(home);
                }
            }
            ui.label(
                egui::RichText::new(format!(
                    "files from: {}",
                    release
                        .urls
                        .iter()
                        .map(|url| {
                            let host = sf_modrepo::download::host_of(url);
                            // No port: a test server's changes every run and a capture must
                            // not.
                            sf_fetch::split_host(&host)
                                .map(|(host, _)| host.to_string())
                                .unwrap_or(host)
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
                .small()
                .weak(),
            );
            ui.label(
                egui::RichText::new(if release.hot {
                    "hot: can appear in the running game without a restart (checked again locally)"
                } else {
                    "restart needed: applies at the next start"
                })
                .small(),
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let installed = shared.installed_version(&self.id);
                let up_to_date = shared
                    .state
                    .get(&self.id)
                    .is_some_and(|row| row.version >= release.version);
                let install_label = match &installed {
                    Some(_) if up_to_date => "Installed",
                    Some(version) => {
                        let _ = version;
                        "Update"
                    }
                    None => "Install",
                };
                if ui
                    .add_enabled(!up_to_date, egui::Button::new(install_label))
                    .clicked()
                {
                    action = Some(Action::Install(self.id.clone()));
                }
                if installed.is_some() && ui.button("Remove").clicked() {
                    action = Some(Action::Remove(self.id.clone()));
                }
                if let Some(row) = shared.state.get(&self.id) {
                    let pin = if row.pinned { "Unpin" } else { "Pin" };
                    if ui.button(pin).clicked() {
                        action = Some(Action::Pin(self.id.clone(), !row.pinned));
                    }
                    if row.previous.is_some() && ui.button("Roll back").clicked() {
                        action = Some(Action::Rollback(self.id.clone()));
                    }
                }
            });
        });
        action
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn opening_another_mod_drops_the_chosen_release() {
        let mut details = Details::default();
        details.open("a".to_string());
        details.chosen = ModVersion::parse("1.2.0");
        details.open("b".to_string());
        assert_eq!(details.chosen, None);
        details.open("b".to_string());
        assert_eq!(details.id, "b");
    }
}

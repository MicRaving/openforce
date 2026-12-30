// SPDX-License-Identifier: GPL-3.0-or-later
//! The Sources tab (plan §9.1.8): the online-browsing switch (off until the player turns it
//! on, with the notice of what it contacts), the repositories (status, last refresh, root
//! fingerprint; Add by URL + fingerprint, Remove, Enable), the cache (size, Clear) and the
//! bundles (Export / Import, for a LAN party without internet) plus Install from file.

use std::path::{Path, PathBuf};

use sf_modrepo::store::RepoLayout;
use sf_modrepo::trust::TrustStore;

use crate::repo::{Action, Shared};

/// One repository line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoRow {
    pub id: String,
    pub url: String,
    pub enabled: bool,
    /// The root fingerprint the player pinned.
    pub fingerprint: String,
    /// The serial of the stored index (0: none yet).
    pub serial: u64,
    /// When it was last refreshed, in words.
    pub refreshed: String,
}

/// The Sources tab's state.
#[derive(Clone, Debug, Default)]
pub struct Sources {
    pub repos: Vec<RepoRow>,
    /// The switch (read from and written to `trust.json`).
    pub online: bool,
    /// The Add fields.
    pub url: String,
    pub fingerprint: String,
    /// The cache size, in bytes.
    pub cache_bytes: u64,
    /// Where a bundle is written or read.
    pub bundle_dir: String,
    /// The online notice was shown.
    pub notice: bool,
}

impl Sources {
    /// Read the repositories and the cache size for `layout` and `trust`.
    pub fn load(&mut self, layout: &RepoLayout, trust: &TrustStore) {
        self.online = trust.online_browsing;
        self.repos = trust
            .repositories
            .iter()
            .map(|repo| {
                let meta = sf_modrepo::store::load_meta(layout, &repo.id).ok();
                RepoRow {
                    id: repo.id.clone(),
                    url: repo.url.clone(),
                    enabled: repo.enabled,
                    fingerprint: repo.root_fingerprint.clone(),
                    serial: repo.last_serial,
                    refreshed: meta
                        .and_then(|meta| meta.fetched)
                        .unwrap_or_else(|| "never".to_string()),
                }
            })
            .collect();
        self.cache_bytes = dir_bytes(&layout.cache_dir());
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, shared: &Shared<'_>) -> Action {
        let mut action = Action::None;
        ui.horizontal(|ui| {
            let mut online = self.online;
            if ui.checkbox(&mut online, "Online mod browsing").changed() {
                action = Action::Online(online);
            }
            if self.online {
                self.notice = true;
            }
        });
        if !self.online {
            ui.label(
                egui::RichText::new(
                    "Off: nothing is contacted. Turning it on contacts the hosts listed here \
                     (they see your IP address; nothing else is sent).",
                )
                .small()
                .weak(),
            );
        } else if !self.notice {
            ui.label(
                egui::RichText::new(
                    "The repositories below are contacted when you browse or refresh; they see \
                     your IP address and which files are fetched. Nothing else is sent.",
                )
                .small()
                .weak(),
            );
        }
        ui.add_space(4.0);
        ui.label(egui::RichText::new("Repositories").strong());
        for repo in &self.repos {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(&repo.id).strong());
                ui.label(egui::RichText::new(display_url(&repo.url)).small().weak());
                if ui.checkbox(&mut { repo.enabled }, "enabled").changed() {
                    action = Action::EnableRepo(repo.id.clone(), !repo.enabled);
                }
                if ui.small_button("Remove").clicked() {
                    action = Action::RemoveRepo(repo.id.clone());
                }
            });
            ui.label(
                egui::RichText::new(format!(
                    "   root {}  -  index serial {}  -  last refresh {}",
                    repo.fingerprint, repo.serial, repo.refreshed
                ))
                .small()
                .weak(),
            );
        }
        if self.repos.is_empty() {
            ui.label(
                egui::RichText::new("No repository yet: add one below.")
                    .small()
                    .weak(),
            );
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label("Add:");
            ui.add(
                egui::TextEdit::singleline(&mut self.url)
                    .hint_text("https://…/index/")
                    .desired_width(220.0),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.fingerprint)
                    .hint_text("root fingerprint (64 hex)")
                    .desired_width(200.0),
            );
            let ready = !self.url.trim().is_empty() && !self.fingerprint.trim().is_empty();
            if ui.add_enabled(ready, egui::Button::new("Add")).clicked() {
                action = Action::AddRepo {
                    url: self.url.clone(),
                    fingerprint: self.fingerprint.clone(),
                };
                self.url.clear();
                self.fingerprint.clear();
            }
        });
        ui.horizontal(|ui| {
            if ui.button("Refresh").clicked() {
                action = Action::Refresh;
            }
            ui.label(
                egui::RichText::new(format!(
                    "cache: {}",
                    crate::launcher::size_words(self.cache_bytes)
                ))
                .small(),
            );
            if ui.small_button("Clear").clicked() {
                action = Action::ClearCache;
            }
        });
        ui.add_space(4.0);
        ui.label(egui::RichText::new("Bundles and files").strong());
        ui.horizontal_wrapped(|ui| {
            ui.label("Folder:");
            ui.add(
                egui::TextEdit::singleline(&mut self.bundle_dir)
                    .hint_text("a bundle folder")
                    .desired_width(260.0),
            );
            let path = PathBuf::from(self.bundle_dir.trim());
            let named = !self.bundle_dir.trim().is_empty();
            if ui
                .add_enabled(named, egui::Button::new("Export bundle"))
                .clicked()
            {
                action = Action::ExportBundle(path.clone());
            }
            if ui
                .add_enabled(named, egui::Button::new("Import bundle"))
                .clicked()
            {
                action = Action::ImportBundle(path.clone());
            }
        });
        if ui.button("Install from file...").clicked() {
            if let Some(path) = crate::platform::pick(
                crate::platform::PickKind::FolderOrFile,
                "A mod package (.ofpak)",
                None,
            )
            .recv()
            .ok()
            .flatten()
            {
                action = Action::InstallFile(path);
            }
        }
        if shared.offline {
            ui.label(
                egui::RichText::new("offline: the cached list is used; installs wait")
                    .small()
                    .color(ui.visuals().warn_fg_color),
            );
        }
        action
    }
}

/// The repository URL as the page shows it: no port (443 is implied, and a test server's port
/// changes every run while a capture must not).
fn display_url(url: &str) -> String {
    let Some((scheme, after)) = url.split_once("://") else {
        return url.to_string();
    };
    let (authority, rest) = match after.split_once('/') {
        Some((authority, rest)) => (authority, format!("/{rest}")),
        None => (after, "/".to_string()),
    };
    let host = sf_fetch::split_host(authority)
        .map(|(host, _)| host)
        .unwrap_or(authority);
    format!("{scheme}://{host}{rest}")
}

/// The bytes under a folder (0 when it does not exist).
pub fn dir_bytes(dir: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&at) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => stack.push(path),
                Ok(kind) if kind.is_file() => {
                    total += entry.metadata().map(|m| m.len()).unwrap_or(0);
                }
                _ => {}
            }
        }
    }
    total
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_cache_size_adds_the_files_under_the_folder() {
        let dir = std::env::temp_dir().join(format!("setup-sources-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("nested")).unwrap();
        std::fs::write(dir.join("a.ofpak"), vec![0u8; 10]).unwrap();
        std::fs::write(dir.join("nested/b.part"), vec![0u8; 5]).unwrap();
        assert_eq!(dir_bytes(&dir), 15);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

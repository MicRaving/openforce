// SPDX-License-Identifier: GPL-3.0-or-later
//! The Browse tab (plan §9.1.2): a search field, the filters (kind, tag, compatible only,
//! not installed), the sort (name, updated, size) and the list of the verified index's mods.
//! A row shows the name, author, latest version, size, kind and its badges; pressing it opens
//! its details. Only verified indexes are ever listed - a document that failed its signature
//! never reaches this page (MODREPO-01-20).

use sf_modrepo::index::ModEntry;

use crate::repo::{Action, Shared};

/// The sort order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Name,
    Updated,
    Size,
}

impl Sort {
    pub fn label(self) -> &'static str {
        match self {
            Sort::Name => "Name",
            Sort::Updated => "Updated",
            Sort::Size => "Size",
        }
    }

    pub fn parse(text: &str) -> Option<Sort> {
        match text.trim().to_ascii_lowercase().as_str() {
            "name" => Some(Sort::Name),
            "updated" | "date" => Some(Sort::Updated),
            "size" => Some(Sort::Size),
            _ => None,
        }
    }
}

/// One row of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub size: u64,
    pub kind: String,
    pub tags: Vec<String>,
    pub repo: String,
    /// The player has it (in the load list).
    pub installed: bool,
    /// The newest release is yanked.
    pub yanked: bool,
    /// The newest release is marked hot by the index (a hint; the classification is local).
    pub hot: bool,
    /// The release date as text.
    pub published: String,
}

/// The Browse tab's state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Browse {
    pub search: String,
    /// `None`: every kind.
    pub kind: Option<String>,
    pub tag: Option<String>,
    pub compatible_only: bool,
    pub not_installed: bool,
    pub sort: Sort,
    /// The mod whose details panel is open.
    pub detail_id: Option<String>,
    /// The list was read once (a note under the field).
    pub listed: bool,
}

impl Browse {
    /// A filter text: `kind=campaign`, `tag=map`, `compatible`, `not-installed`,
    /// `sort=size`, or plain words for the search field.
    pub fn apply_filter_text(&mut self, text: &str) {
        for part in text.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            if let Some((key, value)) = part.split_once('=') {
                match key.trim() {
                    "kind" => self.kind = Some(value.trim().to_string()),
                    "tag" => self.tag = Some(value.trim().to_string()),
                    "sort" => {
                        if let Some(sort) = Sort::parse(value) {
                            self.sort = sort;
                        }
                    }
                    _ => self.search = part.to_string(),
                }
            } else if part.eq_ignore_ascii_case("compatible") {
                self.compatible_only = true;
            } else if part.eq_ignore_ascii_case("not-installed") {
                self.not_installed = true;
            } else {
                self.search = part.to_string();
            }
        }
    }

    /// The index was read again: the list is fresh.
    pub fn reloaded(&mut self) {
        self.listed = true;
    }

    /// The rows that pass the field and the filters, sorted.
    pub fn rows(&self, shared: &Shared<'_>) -> Vec<Row> {
        let needle = self.search.trim().to_ascii_lowercase();
        let mut rows: Vec<Row> = Vec::new();
        for (index, repo) in shared.indexes.iter().zip(shared.index_ids.iter()) {
            for entry in &index.mods {
                if !self.passes(entry, shared, &needle) {
                    continue;
                }
                let Some(release) = entry.latest() else {
                    continue;
                };
                rows.push(Row {
                    id: entry.id.clone(),
                    name: entry.name.clone(),
                    author: entry.authors.first().cloned().unwrap_or_default(),
                    version: release.version.to_string(),
                    size: release.size,
                    kind: entry.kind.as_str().to_string(),
                    tags: entry.tags.clone(),
                    repo: repo.clone(),
                    installed: shared.present.contains(&entry.id),
                    yanked: release.yanked.is_some(),
                    hot: release.hot,
                    published: release.published.to_text(),
                });
            }
        }
        rows.sort_by(|a, b| match self.sort {
            Sort::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            Sort::Updated => b.published.cmp(&a.published).then(a.name.cmp(&b.name)),
            Sort::Size => b.size.cmp(&a.size).then(a.name.cmp(&b.name)),
        });
        rows
    }

    fn passes(&self, entry: &ModEntry, shared: &Shared<'_>, needle: &str) -> bool {
        if !needle.is_empty() {
            let hay = format!(
                "{} {} {} {}",
                entry.name,
                entry.id,
                entry.summary,
                entry.authors.join(" ")
            )
            .to_ascii_lowercase();
            if !hay.contains(needle) {
                return false;
            }
        }
        if let Some(kind) = &self.kind {
            if !entry.kind.as_str().eq_ignore_ascii_case(kind) {
                return false;
            }
        }
        if let Some(tag) = &self.tag {
            if !entry.tags.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
                return false;
            }
        }
        if self.compatible_only {
            let compatible = entry
                .latest()
                .and_then(|release| release.compat.as_ref())
                .is_none_or(|compat| compat.verdict != "Incompatible");
            if !compatible {
                return false;
            }
        }
        if self.not_installed && shared.present.contains(&entry.id) {
            return false;
        }
        true
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, shared: &Shared<'_>) -> Action {
        let mut action = Action::None;
        ui.horizontal_wrapped(|ui| {
            ui.label("Search:");
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text("name, author, words")
                    .desired_width(220.0),
            );
            egui::ComboBox::from_id_salt("repo-kind")
                .selected_text(self.kind.clone().unwrap_or_else(|| "any kind".to_string()))
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(self.kind.is_none(), "any kind")
                        .clicked()
                    {
                        self.kind = None;
                    }
                    for kind in ["Campaign", "Map", "Overlay", "Overhaul", "Pack", "Mod"] {
                        if ui
                            .selectable_label(self.kind.as_deref() == Some(kind), kind)
                            .clicked()
                        {
                            self.kind = Some(kind.to_string());
                        }
                    }
                });
            ui.checkbox(&mut self.compatible_only, "compatible only");
            ui.checkbox(&mut self.not_installed, "not installed");
            egui::ComboBox::from_id_salt("repo-sort")
                .selected_text(self.sort.label())
                .show_ui(ui, |ui| {
                    for sort in [Sort::Name, Sort::Updated, Sort::Size] {
                        ui.selectable_value(&mut self.sort, sort, sort.label());
                    }
                });
        });
        if shared.offline {
            ui.label(
                egui::RichText::new(
                    "offline - the cached list from the last refresh is shown; installing needs a connection",
                )
                .small()
                .color(ui.visuals().warn_fg_color),
            );
        }
        if shared.indexes.is_empty() {
            ui.label(
                egui::RichText::new(
                    "No repository index yet. Sources adds one (or turns online browsing on and \
                     refreshes).",
                )
                .small()
                .weak(),
            );
            return action;
        }
        let rows = self.rows(shared);
        ui.label(
            egui::RichText::new(format!("{} mod(s) listed", rows.len()))
                .small()
                .weak(),
        );
        egui::ScrollArea::vertical()
            .id_salt("repo-browse")
            .max_height(ui.available_height() - 4.0)
            .show(ui, |ui| {
                for row in &rows {
                    let selected = self.detail_id.as_deref() == Some(row.id.as_str());
                    let text = format!(
                        "{}  -  {}  {}  ({}, {})",
                        row.name,
                        row.author,
                        row.version,
                        row.kind,
                        crate::launcher::size_words(row.size)
                    );
                    let response = ui.horizontal_wrapped(|ui| {
                        if ui.selectable_label(selected, text).clicked() {
                            action = Action::Open(row.id.clone());
                        }
                        if row.installed {
                            ui.label(egui::RichText::new("installed").small());
                        }
                        if row.yanked {
                            ui.label(
                                egui::RichText::new("yanked")
                                    .small()
                                    .color(ui.visuals().warn_fg_color),
                            );
                        }
                        if row.hot {
                            ui.label(egui::RichText::new("hot").small());
                        }
                        for tag in &row.tags {
                            ui.label(egui::RichText::new(tag).small().weak());
                        }
                    });
                    let _ = response;
                }
            });
        action
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_filter_text_names_the_kind_the_tag_and_the_flags() {
        let mut browse = Browse::default();
        browse.apply_filter_text("kind=campaign,tag=map,compatible,not-installed,sort=size");
        assert_eq!(browse.kind.as_deref(), Some("campaign"));
        assert_eq!(browse.tag.as_deref(), Some("map"));
        assert!(browse.compatible_only);
        assert!(browse.not_installed);
        assert_eq!(browse.sort, Sort::Size);
        // Plain words are the search field.
        browse.apply_filter_text("greyfell");
        assert_eq!(browse.search, "greyfell");
    }
}

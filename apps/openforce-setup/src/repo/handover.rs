// SPDX-License-Identifier: GPL-3.0-or-later
//! The Handover page (plan §8.3, §9.1.9): the mod list a LAN host's mismatch made the game
//! write. Everything under `host`/`target` came from a remote peer: it is shown as plain
//! text, never as a path, and nothing is installed from it without a verified repository.
//!
//! The page walks the plan's steps: parse (a bad file changes nothing), the stale checks
//! (older than 24 h asks before use, N3; another game version warns; a changed local set
//! recomputes the diff), the diff table (missing / other version / extra / order / not
//! available), the repositories the host named (**offered** with URL and fingerprint, added
//! only by the player, N1), the exact plan (fixed ids, versions and order), the restore
//! point (N2) and, after the apply, the relaunch into the join.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use sf_mod::Handover;
use sf_modrepo::handover_flow::{self, HandoverDiff, StaleChecks};

use crate::repo::{Action, Shared};

/// The Handover page's state.
#[derive(Clone, Debug, Default)]
pub struct HandoverPage {
    handover: Option<Handover>,
    /// The file it was read from (to delete it after a successful apply).
    source: Option<PathBuf>,
    stale: StaleChecks,
    diff: HandoverDiff,
    /// The player accepted an old list (N3).
    use_anyway: bool,
    /// The player accepted a plan with unavailable entries ("the join will still be refused").
    fix_anyway: bool,
    /// Repositories already added from this page.
    added_repos: BTreeSet<String>,
    /// The plan was applied: offer the relaunch.
    pub applied: bool,
    /// The plan's one-line report.
    pub plan_line: String,
    /// The exact plan's actions, for the page.
    pub plan_rows: Vec<String>,
    /// A repository or the plan is being worked on.
    pub working: bool,
    /// The last error of the apply.
    pub error: String,
}

impl HandoverPage {
    /// Read the file the game named (`--mods-handover`): bounded, and a bad file says so
    /// without changing anything.
    pub fn load_file(&mut self, path: &Path) {
        match sf_mod::Handover::load_from(path) {
            Ok(handover) => self.set(handover),
            Err(e) => {
                self.error = format!("the mod list from the game could not be read: {e}");
                self.handover = None;
            }
        }
        self.source = Some(path.to_path_buf());
    }

    /// Take a parsed list (the command line's or `.repo/handover.json`'s).
    pub fn set(&mut self, handover: Handover) {
        self.handover = Some(handover);
        self.stale = StaleChecks::default();
        self.diff = HandoverDiff::default();
        self.use_anyway = false;
        self.fix_anyway = false;
        self.applied = false;
        self.plan_rows.clear();
        self.plan_line.clear();
        self.error.clear();
    }

    pub fn empty(&self) -> bool {
        self.handover.is_none()
    }

    pub fn open(&self) -> bool {
        self.handover.is_some()
    }

    pub fn list(&self) -> Option<&Handover> {
        self.handover.as_ref()
    }

    pub fn source(&self) -> Option<&Path> {
        self.source.as_deref()
    }

    pub fn has_restore_point(&self, layout: &sf_modrepo::store::RepoLayout) -> bool {
        sf_modrepo::handover_flow::RestorePoint::load(layout)
            .ok()
            .flatten()
            .is_some()
    }

    pub fn use_anyway(&mut self) {
        self.use_anyway = true;
    }

    pub fn fix_anyway(&mut self) {
        self.fix_anyway = true;
    }

    pub fn repo_added(&mut self, id: &str) {
        self.added_repos.insert(id.to_string());
    }

    /// The stale checks and the diff, recomputed from the shared facts.
    fn compute(&mut self, shared: &Shared<'_>, game_version: &str, now: u64) {
        let Some(handover) = &self.handover else {
            return;
        };
        let local = handover_flow::local_mods(shared.list, shared.state);
        let local_hash = sf_modrepo::resolve::local_set_hash(shared.list, shared.state);
        self.stale = handover_flow::stale_checks(handover, now, game_version, &local_hash);
        self.diff = handover_flow::diff(handover, &local, shared.indexes);
    }

    /// Whether the plan may be built: nothing unresolved, or the player said "fix what can
    /// be fixed" (the join will still be refused).
    pub fn may_build(&self) -> bool {
        self.fix_anyway || self.diff.not_available.is_empty()
    }

    /// Whether the page must ask before using the list (N3).
    pub fn must_ask(&self) -> bool {
        self.stale.ask_use_anyway && !self.use_anyway
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, shared: &Shared<'_>) -> Action {
        let Some(handover) = self.handover.clone() else {
            return Action::None;
        };
        self.compute(shared, env!("CARGO_PKG_VERSION"), sf_install::unix_now());
        let mut action = Action::None;
        ui.label(
            egui::RichText::new(format!(
                "Mod list from {} ({}), {}",
                handover.host.name,
                handover.host.address,
                sf_modrepo::text::format_timestamp(handover.created)
            ))
            .heading(),
        );
        ui.label(
            egui::RichText::new(
                "The host plays with other mods. Everything below is compared locally.",
            )
            .small()
            .weak(),
        );
        for note in &self.stale.notes {
            let ask = note.contains("use it anyway");
            ui.label(egui::RichText::new(note).small().color(if ask {
                ui.visuals().warn_fg_color
            } else {
                ui.visuals().weak_text_color()
            }));
        }
        if self.must_ask() {
            ui.horizontal(|ui| {
                if ui.button("Use it anyway").clicked() {
                    self.use_anyway = true;
                    action = Action::UseHandoverAnyway;
                }
                ui.label(
                    egui::RichText::new("or go back and ask the host")
                        .small()
                        .weak(),
                );
            });
        }
        ui.add_space(4.0);
        ui.label(egui::RichText::new("What differs").strong());
        let diff = self.diff.clone();
        if diff.is_empty() {
            ui.label("Nothing: your mods already match the host's.");
        }
        if !diff.missing.is_empty() {
            ui.label(format!("missing here: {}", diff.missing.join(", ")));
        }
        for other in &diff.other_version {
            ui.label(format!(
                "other version: {} (host {}, yours {})",
                other.id,
                other.host_version,
                other
                    .local_version
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "none".to_string())
            ));
        }
        if !diff.extra.is_empty() {
            ui.label(format!(
                "extra here (switched off): {}",
                diff.extra.join(", ")
            ));
        }
        if diff.order_differs {
            ui.label("the order differs");
        }
        if !diff.not_available.is_empty() {
            ui.label(
                egui::RichText::new(format!(
                    "not available from any repository you have: {} - ask the host for it",
                    diff.not_available.join(", ")
                ))
                .small()
                .color(ui.visuals().warn_fg_color),
            );
        }
        ui.add_space(4.0);
        // The repositories the host named: offered with URL and fingerprint, never added
        // silently (N1).
        let plan = sf_modrepo::resolve::plan_handover(
            &handover,
            shared.indexes,
            shared.list,
            shared.state,
        );
        for offer in &plan.repo_offers {
            if self.added_repos.contains(&offer.id) {
                continue;
            }
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.label(format!(
                    "The host got some mods from {:?} - add this repository?",
                    offer.id
                ));
                ui.label(egui::RichText::new(&offer.url).small());
                ui.label(
                    egui::RichText::new(format!("root fingerprint {}", offer.root_fingerprint))
                        .small()
                        .weak(),
                );
                if ui.button("Add this repository").clicked() {
                    action = Action::AddHostRepo(offer.clone());
                }
            });
        }
        ui.add_space(4.0);
        if plan.already_equal {
            ui.label("Your mods already match the host's: join again.");
            if ui.button("Join now").clicked() {
                action = Action::JoinNow;
            }
            return action;
        }
        // Rebuilt every frame: a repository added (or refreshed) above changes the plan.
        self.plan_rows.clear();
        for selected in &plan.selected {
            self.plan_rows.push(format!(
                "install {} {} (from {})",
                selected.id, selected.release.version, selected.repo_id
            ));
        }
        for unresolved in &plan.unresolved {
            self.plan_rows.push(format!(
                "cannot get {} {}",
                unresolved.id, unresolved.version
            ));
        }
        self.plan_line = format!(
            "{} action(s), {} unresolved",
            plan.ops.len(),
            plan.unresolved.len()
        );
        if !self.plan_rows.is_empty() {
            ui.label(egui::RichText::new("The plan").strong());
            for row in &self.plan_rows {
                ui.label(egui::RichText::new(row).small());
            }
            ui.label(egui::RichText::new(&self.plan_line).small().weak());
        }
        if !self.error.is_empty() {
            ui.label(
                egui::RichText::new(&self.error)
                    .small()
                    .color(ui.visuals().warn_fg_color),
            );
        }
        ui.add_space(4.0);
        if self.applied {
            ui.horizontal(|ui| {
                if ui.button("Join now").clicked() {
                    action = Action::JoinNow;
                }
                ui.label(
                    egui::RichText::new("or start the game yourself")
                        .small()
                        .weak(),
                );
            });
        } else if self.must_ask() {
            ui.label(
                egui::RichText::new("Use the list first (above).")
                    .small()
                    .weak(),
            );
        } else {
            ui.horizontal(|ui| {
                let enabled = !self.working && self.may_build();
                if ui
                    .add_enabled(enabled, egui::Button::new("Install the host's mods"))
                    .clicked()
                {
                    action = Action::AcceptHandover;
                }
                if !self.may_build() && ui.button("Fix what can be fixed").clicked() {
                    action = Action::FixHandoverAnyway;
                }
                if self.working {
                    ui.spinner();
                }
            });
            ui.label(
                egui::RichText::new(
                    "Your current mods are saved first (Restore my previous mods on the Mods page).",
                )
                .small()
                .weak(),
            );
        }
        action
    }
}

/// The handover plan in lines, for `--plan-only` (the roundtrip test): the same
/// `plan_handover` the page runs, read against the install's stored indexes, state and list.
/// No file is written.
pub fn print_plan(location: &Path, handover_path: &Path) -> Result<Vec<String>, String> {
    let handover = Handover::load_from(handover_path)?;
    let layout = sf_modrepo::store::RepoLayout::new(location);
    let trust = sf_modrepo::trust::TrustStore::load(location)?;
    let indexes: Vec<sf_modrepo::index::IndexDoc> =
        sf_modrepo::store::stored_indexes(&layout, &trust)?
            .into_iter()
            .map(|(_, index)| index)
            .collect();
    let state = sf_mod::RepoState::load(location)?;
    let list = sf_mod::LoadList::load(location)?.unwrap_or_default();
    let plan = sf_modrepo::resolve::plan_handover(&handover, &indexes, &list, &state);
    let mut lines = vec![format!(
        "host {} {}",
        handover.host.name, handover.host.address
    )];
    let local = sf_modrepo::handover_flow::local_mods(&list, &state);
    let diff = sf_modrepo::handover_flow::diff(&handover, &local, &indexes);
    for id in &diff.missing {
        lines.push(format!("missing {id}"));
    }
    for other in &diff.other_version {
        lines.push(format!(
            "other-version {} host {} local {}",
            other.id,
            other.host_version,
            other
                .local_version
                .map(|v| v.to_string())
                .unwrap_or_else(|| "none".to_string())
        ));
    }
    for id in &diff.extra {
        lines.push(format!("extra {id}"));
    }
    for id in &diff.not_available {
        lines.push(format!("not-available {id}"));
    }
    if diff.order_differs {
        lines.push("order-differs".to_string());
    }
    for offer in &plan.repo_offers {
        lines.push(format!(
            "repo-offer {} {} {}",
            offer.id, offer.url, offer.root_fingerprint
        ));
    }
    for selected in &plan.selected {
        lines.push(format!(
            "plan install {} {} {}",
            selected.id, selected.release.version, selected.repo_id
        ));
    }
    for unresolved in &plan.unresolved {
        lines.push(format!(
            "unresolved {} {}",
            unresolved.id, unresolved.version
        ));
    }
    if plan.already_equal {
        lines.push("already-equal".to_string());
    }
    let restore = sf_modrepo::handover_flow::RestorePoint::load(&layout)?.is_some();
    lines.push(format!(
        "restore-point {}",
        if restore { "present" } else { "none" }
    ));
    lines.push(format!("join {}", handover.ret.address));
    Ok(lines)
}

/// The address to rejoin after a handover apply, from the install's `handover.json`
/// (`None` when there is no list or it asks for no join).
pub fn return_address(location: &Path) -> Option<String> {
    Handover::load(location)
        .ok()
        .map(|handover| handover.ret.address)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn an_old_list_must_be_accepted_before_the_plan() {
        let mut page = HandoverPage::default();
        assert!(!page.open());
        page.stale = StaleChecks {
            notes: vec!["this list is from long ago".to_string()],
            ask_use_anyway: true,
            already_equal: false,
        };
        assert!(page.must_ask());
        page.use_anyway();
        assert!(!page.must_ask());
        // Unavailable entries block the plan unless the player says fix what can be fixed.
        page.diff.not_available.push("host_only".to_string());
        assert!(!page.may_build());
        page.fix_anyway();
        assert!(page.may_build());
    }
}

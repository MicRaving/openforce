// SPDX-License-Identifier: GPL-3.0-or-later
//! The Plan page (plan §9.1.4): everything a plan will do, in order, before anything is
//! written - the actions, the download total, the disk left after them, the warnings, the
//! author keys trusted for the first time, and the one line the running game decides:
//! "applies now" (hot) or "applies at restart". Accept runs it; Cancel changes nothing.

use sf_modrepo::install::ApplyMode;

use crate::repo::{Action, Shared};

/// One action of the plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanRow {
    /// "install", "update" or "remove".
    pub op: String,
    pub id: String,
    pub version: String,
    pub size: u64,
    /// The change can be mounted in the running game.
    pub hot: bool,
}

/// The plan Accept runs.
pub struct ReadyPlan {
    pub mode: ApplyMode,
    pub pending: sf_mod::PendingApply,
    pub apply_plan: sf_mod::ApplyPlan,
}

/// Everything a resolved plan page shows and runs (one argument to [`PlanPage::show`]).
pub struct PlanData {
    pub rows: Vec<PlanRow>,
    pub warnings: Vec<String>,
    pub mode: ApplyMode,
    pub total: u64,
    pub disk_after: Option<u64>,
    pub new_keys: Vec<String>,
    pub apply_plan: sf_mod::ApplyPlan,
    pub pending: sf_mod::PendingApply,
}

/// The plan page's state.
#[derive(Default)]
pub struct PlanPage {
    /// The page is shown (a plan was resolved).
    pub open: bool,
    /// The plan is ready to accept (no dead end).
    pub ready: bool,
    pub rows: Vec<PlanRow>,
    pub warnings: Vec<String>,
    /// A dead end's report (the plan cannot be built).
    pub dead_end: Option<String>,
    /// How the change takes effect in a running game, decided once.
    pub mode: Option<ApplyMode>,
    /// Author keys the player has not trusted yet.
    pub new_keys: Vec<String>,
    pub total: u64,
    /// The free space on the install after the plan (`None`: unknown).
    pub disk_after: Option<u64>,
    /// The plan itself (held until Accept).
    pub apply_plan: Option<sf_mod::ApplyPlan>,
    /// The marker Accept writes.
    pub pending: Option<sf_mod::PendingApply>,
}

impl PlanPage {
    /// Show a ready plan.
    pub fn show(&mut self, data: PlanData) {
        self.open = true;
        self.ready = true;
        self.rows = data.rows;
        self.warnings = data.warnings;
        self.dead_end = None;
        self.mode = Some(data.mode);
        self.new_keys = data.new_keys;
        self.total = data.total;
        self.disk_after = data.disk_after;
        self.apply_plan = Some(data.apply_plan);
        self.pending = Some(data.pending);
    }

    /// Show a dead end instead of a plan.
    pub fn refuse(&mut self, report: String) {
        self.open = true;
        self.ready = false;
        self.rows.clear();
        self.dead_end = Some(report);
        self.apply_plan = None;
        self.pending = None;
    }

    /// Nothing shown any more.
    pub fn clear(&mut self) {
        *self = PlanPage::default();
    }

    /// The plan Accept runs: its mode, the marker to write and the transaction.
    pub fn ready_plan(&mut self) -> Option<ReadyPlan> {
        if !self.ready {
            return None;
        }
        Some(ReadyPlan {
            mode: self.mode?,
            pending: self.pending.clone()?,
            apply_plan: self.apply_plan.take()?,
        })
    }

    /// The line the running game decides.
    pub fn mode_line(&self) -> String {
        match self.mode {
            Some(ApplyMode::Now) if self.rows.iter().all(|row| row.hot) => {
                "applies now: the running game mounts it at its main menu".to_string()
            }
            Some(ApplyMode::Now) => {
                "applies now: the game is not running (Start game when done)".to_string()
            }
            Some(ApplyMode::Prepared) => {
                "applies at restart: the running game keeps its set; Ready - Restart now, or Later"
                    .to_string()
            }
            None => String::new(),
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, _shared: &Shared<'_>) -> Option<Action> {
        if !self.open {
            return None;
        }
        let mut action = None;
        egui::Window::new("Plan")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ui.ctx(), |ui| {
                if let Some(report) = &self.dead_end {
                    ui.label(egui::RichText::new(report).color(ui.visuals().warn_fg_color));
                }
                for row in &self.rows {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!("{} {}", row.op, row.id));
                        ui.label(egui::RichText::new(&row.version).weak());
                        ui.label(
                            egui::RichText::new(crate::launcher::size_words(row.size))
                                .small()
                                .weak(),
                        );
                        if row.hot {
                            ui.label(egui::RichText::new("hot").small());
                        }
                    });
                }
                if self.ready {
                    ui.separator();
                    ui.label(format!(
                        "download: {}",
                        crate::launcher::size_words(self.total)
                    ));
                    if let Some(after) = self.disk_after {
                        ui.label(format!(
                            "disk after: {}",
                            crate::launcher::size_words(after)
                        ));
                    }
                    ui.label(egui::RichText::new(self.mode_line()).small());
                }
                for warning in &self.warnings {
                    ui.label(
                        egui::RichText::new(warning)
                            .small()
                            .color(ui.visuals().warn_fg_color),
                    );
                }
                for key in &self.new_keys {
                    ui.label(
                        egui::RichText::new(format!("first time: the author key {key}")).small(),
                    );
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if self.ready && ui.button("Accept").clicked() {
                        action = Some(Action::AcceptPlan);
                    }
                    if ui.button("Cancel").clicked() {
                        action = Some(Action::CancelPlan);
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
    fn each_apply_mode_says_what_happens_to_the_running_game() {
        let mut plan = PlanPage {
            mode: Some(ApplyMode::Now),
            ..PlanPage::default()
        };
        assert!(plan.mode_line().contains("applies now"));
        plan.rows.push(PlanRow {
            op: "install".to_string(),
            id: "demo".to_string(),
            version: "1.0".to_string(),
            size: 10,
            hot: true,
        });
        assert!(plan.mode_line().contains("main menu"));
        plan.mode = Some(ApplyMode::Prepared);
        assert!(plan.mode_line().contains("Restart now"));
        // A dead end never offers Accept.
        plan.refuse("no release satisfies it".to_string());
        assert!(plan.open && !plan.ready && plan.apply_plan.is_none());
    }
}

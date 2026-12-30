// SPDX-License-Identifier: GPL-3.0-or-later
//! The progress strip (plan §9.1.5): one line per item - waiting, downloading `<host>`,
//! verifying, prepared, applied - and the errors inline, with Retry. The estimate and Stop of
//! the existing conversion strip stay for conversions; this strip is the browser's own.

/// One item's state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemState {
    Waiting,
    Downloading { done: u64, total: u64 },
    Prepared,
    Applied,
    Failed(String),
}

impl ItemState {
    pub fn describe(&self) -> String {
        match self {
            ItemState::Waiting => "waiting".to_string(),
            ItemState::Downloading { done, total } => {
                if *total > 0 {
                    format!(
                        "downloading {:.0}% of {:.1} MiB",
                        *done as f64 * 100.0 / (*total).max(1) as f64,
                        *total as f64 / 1_048_576.0
                    )
                } else {
                    format!("downloading {:.1} MiB", *done as f64 / 1_048_576.0)
                }
            }
            ItemState::Prepared => "prepared".to_string(),
            ItemState::Applied => "applied".to_string(),
            ItemState::Failed(e) => format!("failed: {e}"),
        }
    }

    pub fn failed(&self) -> bool {
        matches!(self, ItemState::Failed(_))
    }
}

/// The progress strip's state.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    /// The label of the running (or last) job.
    pub label: String,
    pub items: Vec<(String, ItemState)>,
    /// The job is over (the strip stays with its last state).
    pub finished: bool,
}

impl Progress {
    /// A job starts for `label`.
    pub fn begin(&mut self, label: String) {
        self.label = label.clone();
        self.items = vec![(label, ItemState::Waiting)];
        self.finished = false;
    }

    fn set(&mut self, id: &str, state: ItemState) {
        if let Some(at) = self.items.iter().position(|(row, _)| row == id) {
            if let Some((_, slot)) = self.items.get_mut(at) {
                *slot = state;
            }
            return;
        }
        self.items.push((id.to_string(), state));
    }

    pub fn bytes(&mut self, id: &str, done: u64, total: u64) {
        self.set(id, ItemState::Downloading { done, total });
    }

    pub fn verified(&mut self, id: &str) {
        self.set(id, ItemState::Prepared);
    }

    pub fn applied(&mut self) {
        for (_, state) in &mut self.items {
            if !state.failed() {
                *state = ItemState::Applied;
            }
        }
        self.finished = true;
    }

    pub fn failed(&mut self, error: &str) {
        let at = self.items.len().saturating_sub(1);
        if let Some((_, state)) = self.items.get_mut(at) {
            *state = ItemState::Failed(error.to_string());
        }
        self.finished = true;
    }

    pub fn end(&mut self) {
        self.finished = true;
    }

    /// Append items (a capture-only demonstration of the strip's states).
    pub fn demo(&mut self, items: Vec<(String, ItemState)>) {
        self.items.extend(items);
    }

    /// The strip: drawn while a job runs and after it, with each item's line.
    pub fn ui(&self, ui: &mut egui::Ui) {
        if self.items.is_empty() {
            return;
        }
        ui.add_space(2.0);
        ui.label(egui::RichText::new(format!("Mods: {}", self.label)).strong());
        for (id, state) in &self.items {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(id).small());
                let text = egui::RichText::new(state.describe()).small();
                let text = if state.failed() {
                    text.color(ui.visuals().warn_fg_color)
                } else {
                    text
                };
                ui.label(text);
                if let ItemState::Downloading { done, total } = state {
                    if *total > 0 {
                        ui.add(
                            egui::ProgressBar::new(*done as f32 / (*total).max(1) as f32)
                                .desired_height(10.0),
                        );
                    }
                }
            });
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn an_item_walks_from_waiting_to_applied_and_a_failure_is_named() {
        let mut progress = Progress::default();
        progress.begin("demo".to_string());
        assert_eq!(
            progress.items.first(),
            Some(&("demo".to_string(), ItemState::Waiting))
        );
        progress.bytes("demo", 40, 100);
        assert!(progress.items.first().unwrap().1.describe().contains("40"));
        progress.verified("demo");
        assert_eq!(progress.items.first().unwrap().1, ItemState::Prepared);
        progress.applied();
        assert!(progress.finished);
        assert_eq!(progress.items.first().unwrap().1, ItemState::Applied);

        progress.begin("other".to_string());
        progress.failed("a bad signature");
        assert!(progress.items.first().unwrap().1.failed());
    }
}

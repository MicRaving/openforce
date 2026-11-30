// SPDX-License-Identifier: GPL-3.0-or-later
//! The Game data tab's body: the **Friendly view** (the UX-14 catalogue) and the **Raw tables**
//! mode, the two views of one tab.
//!
//! [`crate::dbedit::data_tab`] is the catalogue (`docs/spec/EDITOR-CATALOG.md` §11): one search,
//! the kind chips and filters, multi-select with **Set for all**, **Used by**, **My changes**,
//! **Compare** and the rich spell editor behind the Spells chip.
//!
//! **Raw tables** ([`crate::dbedit::show`]) is a mode, not a sibling: every table of the install's
//! `GameData.cff` with its columns in the shared property look, for the modder who needs a field
//! the catalogue does not name. The old **Build trees** family and the Data tab's **Factions**
//! view are gone (UX-14): the build tree is the Factions editor's Buildings tab, and the races are
//! its rows.

use crate::catalog::PlacedSet;
use crate::dbedit::DataState;

/// Which view of the data the tab shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Family {
    /// The UX-14 catalogue: one search, kind chips, filters, details and the inspector.
    #[default]
    Data,
    /// The classic grid over every table, in the shared property look.
    AllTables,
}

/// The Data tab's own state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DataTabState {
    /// The family shown.
    pub family: Family,
}

impl DataTabState {
    /// The families, in the order the switch shows them.
    pub const ALL: [(&'static str, Family); 2] = [
        ("Friendly view", Family::Data),
        ("Raw tables", Family::AllTables),
    ];
}

/// Draw the Data tab. `true` when this frame changed the tables.
pub fn data_tab(
    ui: &mut egui::Ui,
    state: &mut DataTabState,
    data: &mut DataState,
    placed: Option<&PlacedSet>,
) -> bool {
    let mut edited = false;
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Game data")
                .strong()
                .size(crate::ui::style::TITLE),
        );
        ui.add_space(8.0);
        let mut selected = state.family;
        let families = DataTabState::ALL.map(|(_, family)| family);
        if let Some(family) =
            crate::ui::widgets::segmented(ui, &mut selected, &families, |family| {
                DataTabState::ALL
                    .iter()
                    .find(|(_, candidate)| *candidate == family)
                    .map_or("", |(label, _)| label)
                    .to_owned()
            })
        {
            state.family = family;
        }
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new(match state.family {
                Family::Data => {
                    "One catalogue: search every kind, pick a chip, filter, then edit the row. \
                     Ctrl+click selects several for Set for all."
                }
                Family::AllTables => {
                    "Every table of the install's GameData.cff, with every column in the shared \
                     property look."
                }
            })
            .small()
            .weak(),
        );
    });
    ui.separator();
    match state.family {
        Family::Data => edited = crate::dbedit::data_tab(ui, data, placed),
        Family::AllTables => crate::dbedit::show(ui, &mut data.dbedit),
    }
    edited
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_family_draws_without_a_document() {
        // The tab must draw before anything is loaded (the load form is the tab's own), and the
        // raw tables mode must be reachable without a table.
        let ctx = egui::Context::default();
        let mut state = DataTabState::default();
        let mut data = DataState::new();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..egui::RawInput::default()
        };
        for (_, family) in DataTabState::ALL {
            state.family = family;
            let mut output = ctx.run_pass(input.clone(), |ctx| {
                crate::ui::style::apply(ctx);
                ctx.root_ui(|ui| {
                    let _ = data_tab(ui, &mut state, &mut data, None);
                });
            });
            output.textures_delta.clear();
            assert!(!output.shapes.is_empty(), "{family:?} draws");
        }
    }

    /// Two families, in the mockup's words: the catalogue is the friendly view, the columns are
    /// the raw mode. The Build trees family is gone (UX-14).
    #[test]
    fn the_families_are_the_catalogue_and_the_raw_tables() {
        let labels: Vec<&str> = DataTabState::ALL.iter().map(|(label, _)| *label).collect();
        assert_eq!(labels, ["Friendly view", "Raw tables"]);
        assert_eq!(DataTabState::default().family, Family::Data);
        assert_eq!(DataTabState::ALL.len(), 2);
    }
}

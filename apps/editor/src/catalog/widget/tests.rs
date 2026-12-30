// SPDX-License-Identifier: GPL-3.0-or-later
//! The widgets over a synthetic catalogue: the filter path and a headless egui draw.

use super::super::kinds::tests::fixture;
use super::*;
use crate::catalog::kinds::{Catalog, Category, Entry, IconSpec};

/// A catalogue state over the fixture database, with no install (the icons stay initial).
fn state() -> CatalogState {
    let mut state = CatalogState::new();
    let db = fixture();
    state.load_database(&db);
    state
}

/// Run one headless frame of the widgets, the way `app.rs` drives its panels.
fn frame(state: &mut CatalogState) -> egui::FullOutput {
    let ctx = egui::Context::default();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1400.0, 900.0),
        )),
        ..egui::RawInput::default()
    };
    let mut output = ctx.run_pass(input.clone(), |ctx| {
        ctx.root_ui(|root| {
            egui::CentralPanel::default().show(root, |ui| show(ui, state));
        });
    });
    output.textures_delta.clear();
    ctx.run_pass(input, |ctx| {
        ctx.root_ui(|root| {
            egui::CentralPanel::default().show(root, |ui| show(ui, state));
        });
    })
}

#[test]
fn the_palette_and_the_list_draw_a_frame() {
    let mut state = state();
    let output = frame(&mut state);
    assert!(!output.shapes.is_empty(), "the widgets drew nothing");
}

#[test]
fn the_search_step_filters_and_the_kind_step_switches() {
    let mut state = state();
    state.apply_step("kind=units").expect("units is a kind");
    assert_eq!(state.shown(), Kind::Units);
    state.apply_step("search=orc").expect("a search step");
    let visible: Vec<&Entry> = state
        .catalog()
        .entries(Kind::Units)
        .iter()
        .filter(|entry| state.filter().matches(entry))
        .collect();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].id, 1002);
    // A second kind starts with no category (the filter's categories are per kind).
    state
        .apply_step("category=role:worker")
        .expect("a category step");
    assert!(state.filter().chosen.contains("role:worker"));
    state.apply_step("kind=buildings").expect("a kind step");
    assert!(state.filter().chosen.is_empty());
    assert!(state.apply_step("kind=starships").is_err());
}

#[test]
fn a_pick_is_remembered() {
    let mut state = state();
    state.select(Kind::Items, 702);
    assert_eq!(
        state.selected(),
        Some(Pick {
            kind: Kind::Items,
            id: 702
        })
    );
}

/// Whether `name` is drawn inside its clip rectangle after `frames` frames of the units list in a
/// window too short for all rows.
fn list_shows_for(
    state: &mut CatalogState,
    ctx: &egui::Context,
    name: &str,
    frames: usize,
) -> bool {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(600.0, 110.0),
        )),
        ..egui::RawInput::default()
    };
    let mut shown = false;
    for _ in 0..frames {
        let mut output = ctx.run_pass(input.clone(), |ctx| {
            ctx.root_ui(|root| {
                egui::CentralPanel::default().show(root, |ui| {
                    list(ui, state, Kind::Units, None);
                });
            });
        });
        output.textures_delta.clear();
        shown = output.shapes.iter().any(|clipped| match &clipped.shape {
            egui::Shape::Text(text) => {
                text.galley.text() == name
                    && clipped
                        .clip_rect
                        .contains_rect(egui::Rect::from_min_size(text.pos, text.galley.size()))
            }
            _ => false,
        });
    }
    shown
}

fn list_shows(state: &mut CatalogState, ctx: &egui::Context, name: &str) -> bool {
    list_shows_for(state, ctx, name, 1)
}

#[test]
fn the_frame_that_honours_a_jump_already_shows_the_row() {
    let mut state = state();
    let last = state
        .catalog()
        .entries(Kind::Units)
        .last()
        .expect("the fixture has units")
        .clone();
    let ctx = egui::Context::default();
    state.set_shown(Kind::Units);
    // The list learns its row pitch on a drawn frame, as it does before any jump a person or a
    // script makes (the kind is picked first).
    assert!(!list_shows_for(&mut state, &ctx, &last.name, 1));
    state.select(Kind::Units, last.id);
    assert!(
        list_shows_for(&mut state, &ctx, &last.name, 1),
        "the jump's own frame paints the row: a capture on it must show the row"
    );
}

#[test]
fn a_row_chosen_from_outside_is_scrolled_into_view_even_past_a_filter() {
    let mut state = state();
    let last = state
        .catalog()
        .entries(Kind::Units)
        .last()
        .expect("the fixture has units")
        .clone();
    let ctx = egui::Context::default();
    state.set_shown(Kind::Units);
    assert!(
        !list_shows(&mut state, &ctx, &last.name),
        "the short window must hide the last row, or this test proves nothing"
    );
    state.select(Kind::Units, last.id);
    assert!(
        list_shows(&mut state, &ctx, &last.name),
        "the jumped row is in view"
    );
    // A filter that would hide the row gives way to the jump.
    state
        .apply_step("search=nothing matches this")
        .expect("step");
    state.select(Kind::Units, last.id);
    assert!(list_shows(&mut state, &ctx, &last.name));
    assert!(state.filter().search.is_empty());
}

#[test]
fn the_category_rows_group_the_flyout() {
    let catalog = Catalog::from_database(&fixture());
    let rows = category_rows(&catalog, Kind::Units);
    assert!(rows.contains_key("Race"));
    assert!(rows.contains_key("Role"));
    let roles = rows.get("Role").expect("the role group");
    assert!(roles
        .iter()
        .any(|summary| summary.category.id == "role:worker" && summary.count == 1));
    let label = category_label(&catalog, Kind::Units, "role:worker").expect("a label");
    assert_eq!(
        label,
        Category {
            id: "role:worker".to_string(),
            group: "Role",
            label: "Worker".to_string(),
            raw: None,
        }
    );
}

#[test]
fn the_object_tile_is_a_static_thumbnail_request() {
    // Objects have no shipped UI picture: the grid asks for a static model thumbnail and draws
    // its initial until the picture arrives.
    let mut state = state();
    state.set_shown(Kind::Objects);
    let output = frame(&mut state);
    assert!(!output.shapes.is_empty());
    let object = &state.catalog().entries(Kind::Objects)[0];
    assert!(matches!(
        object.icon,
        IconSpec::Static { chunk, .. } if chunk == crate::catalog::kinds::OBJECTS
    ));
}

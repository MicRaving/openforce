// SPDX-License-Identifier: GPL-3.0-or-later
//! The Map tab's palette pane: the shared catalogue's icon grid with the placement-only bits.
//!
//! # What is the catalogue's and what is ours
//!
//! The icon grid, its category flyout, the search and the "placed on this map" filter are
//! [`crate::catalog`]'s (`palette_with_placed_drag`, one [`CatalogState`] per editor). This module
//! adds what only placing needs (UX-15):
//!
//! * **the family tabs** — Buildings, Units, Objects — as one segmented row instead of the old
//!   three folding categories the right bar buried under "Map painting";
//! * **Favourites** — the types the author starred, first in the pane, one click from holding them
//!   and one drag from the map. A star is kept per family in [`PlaceState::favourites`] (a
//!   right-click on a tile, or the star beside the pane's title, toggles it);
//! * **recently used**, carried by the catalogue's own row;
//! * **the placed set**, built from the map's records so the catalogue's filter knows what stands
//!   on this map;
//! * **the drag** — a tile dragged out of the grid arms the type (the viewport draws its ghost);
//!   releasing over the map places it ([`PlaceState::begin_drag`], `drop_at`);
//! * **the objects the map loader refuses**: `sf_game::footprint::world_object_placed` says which
//!   `0x1D` types a campaign load places (MAP-01-T1: `0x01..=0x7F` are not placed). The shared
//!   grid owns its tiles, so the refused types are listed dimmed under it, with the reason on
//!   hover; placing one still works (the author may target another load path) and says so in the
//!   status line.
//!
//! The start-point marker and its name field left this pane in UX-15: a start point is a tool of
//! the viewport's tool strip now, with its name in the inspector.
//!
//! # Rotation and size
//!
//! Every family but the start points stores a whole-degree angle (MAP-01-P1); no placement chunk
//! stores a size, so the panel's Shift+wheel explains that instead of inventing a field.

use crate::catalog::widget::CatalogState;
use crate::catalog::{Kind, PlacedSet};

use super::model::{Family, Pick, PlaceState};
use crate::terrain::map::OpenMap;

/// The catalogue kind a placement family is listed under; `None` for the records the catalogue
/// does not hold (a start point, a portal).
pub fn kind_of(family: Family) -> Option<Kind> {
    match family {
        Family::Building => Some(Kind::Buildings),
        Family::Unit => Some(Kind::Units),
        Family::Object | Family::Monument => Some(Kind::Objects),
        Family::Portal | Family::StartPoint => None,
    }
}

/// The unit or building type a placement names, as the catalogue keys it.
pub fn kind_id_of(
    state: &PlaceState,
    map: &OpenMap,
    selection: super::model::Selection,
) -> Option<(Kind, u16)> {
    let family = selection.family()?;
    let kind = kind_of(family)?;
    let id = state.kind_of(map, selection)?;
    Some((kind, id))
}

/// The map's placements as the catalogue's "placed on this map" filter wants them: every type
/// with at least one record (buildings from the map's own starting-buildings list).
pub fn placed_set(state: &PlaceState, map: &OpenMap) -> PlacedSet {
    let mut set = PlacedSet::default();
    for record in map.start_buildings().records() {
        set.insert(Kind::Buildings, u16::from(record.building_type));
    }
    for id in state.placed_ids(Family::Unit) {
        set.insert(Kind::Units, id);
    }
    for id in state.placed_ids(Family::Object) {
        set.insert(Kind::Objects, id);
    }
    for id in state.placed_ids(Family::Monument) {
        set.insert(Kind::Objects, id);
    }
    set
}

/// The three families the pane has a grid for, in tab order.
pub const TABS: [(Family, &str); 3] = [
    (Family::Building, "Buildings"),
    (Family::Unit, "Units"),
    (Family::Object, "Objects"),
];

/// The family the pane shows: the open tab, or Buildings when none was picked yet.
pub fn shown_family(state: &PlaceState) -> Family {
    state.open_category.unwrap_or(Family::Building)
}

/// The palette pane (UX-15): the family tabs, the favourites, the recently used row and the
/// catalogue's icon grid. Returns whether the frame changed the held type.
pub fn pane(
    ui: &mut egui::Ui,
    state: &mut PlaceState,
    catalog: &mut CatalogState,
    map: &OpenMap,
) -> bool {
    if !state.loaded() {
        ui.label(
            egui::RichText::new("Open a map to place its buildings, units and objects")
                .small()
                .weak(),
        );
        return false;
    }
    let shown = shown_family(state);
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for (family, label) in TABS {
            let count = match family {
                Family::Building => map.start_buildings().len(),
                other => state.count(other),
            };
            let title = format!("{label} · {count}");
            if ui
                .selectable_label(shown == family, title)
                .on_hover_text(match family {
                    Family::Building if map.building_source().is_none() => {
                        "The map's starting buildings (chunk 0xB): it carries none yet, so a save \
                         adds the chunk with the first building"
                    }
                    Family::Building => {
                        "The map's starting buildings (chunk 0xB): what the game's start builds"
                    }
                    Family::Unit => "Units placed on the map (chunk 0xC)",
                    _ => "Objects and monuments on the map (chunks 0x1D and 0x1E)",
                })
                .clicked()
            {
                state.open_category = Some(family);
            }
        }
    });
    changed |= favourites(ui, state, shown);
    changed |= match shown {
        Family::Unit => grid(ui, state, catalog, map, Kind::Units, |_| Family::Unit),
        Family::Object => objects(ui, state, catalog, map),
        Family::Building | Family::Monument | Family::Portal | Family::StartPoint => {
            grid(ui, state, catalog, map, Kind::Buildings, |_| {
                Family::Building
            })
        }
    };
    changed |= held_line(ui, state);
    if let Some(status) = &state.status {
        ui.separator();
        ui.label(egui::RichText::new(status).small());
    }
    changed
}

/// The favourites of the shown family: the star of the held type, then one row per starred type.
fn favourites(ui: &mut egui::Ui, state: &mut PlaceState, shown: Family) -> bool {
    let Some(kind) = kind_of(shown) else {
        return false;
    };
    let ids: Vec<u16> = state
        .favourites
        .iter()
        .filter(|(family, _)| kind_of(*family) == Some(kind))
        .map(|(_, id)| *id)
        .take(12)
        .collect();
    let mut changed = false;
    ui.horizontal(|ui| {
        let starred = state
            .held
            .as_ref()
            .filter(|pick| kind_of(pick.family) == Some(kind))
            .is_some_and(|pick| state.is_favourite(pick.family, pick.id));
        let word = if starred {
            "Favourite"
        } else {
            "Star the held type"
        };
        let label = format!("{} {word}", crate::ui::icons::Icon::Star.glyph());
        let response = ui
            .add(egui::Button::new(egui::RichText::new(label).small()).frame(false))
            .on_hover_text(
                "Stars the type the palette holds, so it stands first in this pane on every map \
                 (a right-click on a tile does the same)",
            );
        if response.clicked() {
            if let Some(pick) = state.held.clone() {
                state.toggle_favourite(pick.family, pick.id);
                changed = true;
            }
        }
    });
    if ids.is_empty() {
        ui.label(egui::RichText::new("No favourites yet").small().weak());
        return changed;
    }
    ui.label(egui::RichText::new("Favourites").small().weak());
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
        for id in ids {
            let name = state
                .catalog_name(shown, id)
                .unwrap_or_else(|| format!("{} {id}", shown.label()));
            let held = state
                .held
                .as_ref()
                .is_some_and(|pick| pick.family == shown && pick.id == id);
            let response = ui
                .add(egui::Button::selectable(
                    held,
                    egui::RichText::new(&name).small(),
                ))
                .on_hover_text(format!(
                    "{name}\nid {id} · click to hold it, drag it onto the map, right-click to \
                     unstar"
                ));
            if response.clicked() {
                state.toggle_pick(shown, id);
                changed = true;
            }
            if response.dragged() {
                state.begin_drag(shown, id);
            }
            if response.secondary_clicked() {
                state.toggle_favourite(shown, id);
                changed = true;
            }
        }
    });
    changed
}

/// The held type, its angle and how to let go; the one line the pane always ends with.
fn held_line(ui: &mut egui::Ui, state: &mut PlaceState) -> bool {
    let Some(held) = state.held.as_ref() else {
        return false;
    };
    let name = held.name.clone();
    let angle = held.angle;
    let mut changed = false;
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(format!("Holding {name}")).strong());
        if ui
            .small_button("Let go")
            .on_hover_text("Esc does the same")
            .clicked()
        {
            state.held = None;
            changed = true;
        }
    });
    ui.label(
        egui::RichText::new(format!(
            "Click the map to place it, or drag it from here · {angle}° (Ctrl+wheel turns it) · \
             Shift+wheel says why nothing is stored to size"
        ))
        .small()
        .weak(),
    );
    changed
}

/// How many recently used types a palette shows.
const RECENT_SHOWN: usize = 8;

/// The ids of the recently used types of one catalogue kind, newest first.
pub fn recent_ids(state: &PlaceState, kind: Kind) -> Vec<u16> {
    state
        .recent
        .iter()
        .filter(|(family, _)| kind_of(*family) == Some(kind))
        .map(|(_, id)| *id)
        .take(RECENT_SHOWN)
        .collect()
}

/// One kind's palette: "Recently used", then the clustered grid. A click holds the type, a click
/// on the held type lets it go (the cursor is the selector again); a drag arms the type and a
/// release over the map places it (UX-15). The grid's highlight is the held type.
fn grid(
    ui: &mut egui::Ui,
    state: &mut PlaceState,
    catalog: &mut CatalogState,
    map: &OpenMap,
    kind: Kind,
    family_of: fn(u16) -> Family,
) -> bool {
    let held = state
        .held
        .as_ref()
        .filter(|pick| kind_of(pick.family) == Some(kind))
        .map(|pick| crate::catalog::widget::Pick { kind, id: pick.id });
    catalog.set_selected(held);
    let recent = recent_ids(state, kind);
    let mut clicked = None;
    let mut dragged = None;
    if !recent.is_empty() {
        ui.label(egui::RichText::new("Recently used").small().weak());
        clicked = catalog.recent_row(ui, kind, &recent).map(|pick| pick.id);
        ui.add_space(2.0);
    }
    let placed = placed_set(state, map);
    let answer = catalog.palette_with_placed_drag(ui, kind, Some(&placed));
    if answer.clicked.is_some() {
        clicked = answer.clicked;
    }
    if answer.dragged.is_some() {
        dragged = answer.dragged;
    }
    let mut changed = false;
    if let Some(id) = dragged {
        // The drag arms the type and remembers where it came from: the viewport places it when
        // the button is released over the map.
        state.begin_drag(family_of(id), id);
        changed = true;
    }
    if let Some(id) = clicked {
        let holding = state.toggle_pick(family_of(id), id);
        if !holding {
            catalog.set_selected(None);
        }
        changed = true;
    }
    changed
}

/// The family a row of the objects grid is placed as: a monument row is a monument record (the
/// Monuments family), every other row an object record.
fn object_row_family(id: u16) -> Family {
    if super::model::is_monument_type(id) {
        Family::Monument
    } else {
        Family::Object
    }
}

/// The objects palette (corpses, chests and every other lootable object among them), with the
/// types the map loader refuses listed under the grid.
pub fn objects(
    ui: &mut egui::Ui,
    state: &mut PlaceState,
    catalog: &mut CatalogState,
    map: &OpenMap,
) -> bool {
    let changed = grid(ui, state, catalog, map, Kind::Objects, object_row_family);
    refused(ui, state, catalog, Kind::Objects);
    changed
}

/// The catalogue rows whose type the map loader does not place, dimmed under the grid with the
/// reason on hover; a click still holds the type (the placement says why it may not show).
fn refused(ui: &mut egui::Ui, state: &mut PlaceState, catalog: &CatalogState, kind: Kind) {
    let refused: Vec<(u16, String)> = catalog
        .catalog()
        .entries(kind)
        .iter()
        .filter(|entry| !placeable(kind, entry.id))
        .map(|entry| (entry.id, entry.name.clone()))
        .collect();
    if refused.is_empty() {
        return;
    }
    egui::CollapsingHeader::new(format!("Not placed by the map loader ({})", refused.len()))
        .id_salt(("place-refused", kind.key()))
        .default_open(false)
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(
                    "These types sit outside the id ranges the map loader accepts (MAP-01-T1); a \
                 placed one is kept in the file but draws nothing in the game.",
                )
                .small()
                .color(ui.visuals().weak_text_color()),
            );
            ui.horizontal_wrapped(|ui| {
                for (id, name) in refused {
                    let short: String = name.chars().take(22).collect();
                    let response = ui.add(egui::Button::new(egui::RichText::new(short).weak()));
                    let response = response
                        .on_hover_text(format!("{name}\nid {id} · not in the loader's ranges"));
                    if response.clicked() {
                        state.hold_pick(object_row_family(id), id);
                    }
                }
            });
        });
}

/// Whether the map loader places a catalogue type (only `0x1D` objects have a range rule).
pub fn placeable(kind: Kind, id: u16) -> bool {
    match kind {
        Kind::Objects => sf_game::footprint::world_object_placed(id),
        _ => true,
    }
}

/// The pick a palette row holds for a catalogue entry.
pub fn pick_for(family: Family, id: u16, name: String) -> Pick {
    Pick::new(family, id, name)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The map's own records become the catalogue's placed set (a starting building, a unit and
    /// an object, each under its own kind).
    #[test]
    fn the_placed_set_is_built_from_the_map() {
        let dir = std::env::temp_dir().join("openforce-place-placed-set");
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("placed.map");
        std::fs::write(&path, crate::place::model::tests_support::sample_map()).expect("write");
        let mut map = crate::terrain::map::OpenMap::open(&path).expect("opens");
        let mut place = PlaceState::new();
        place.load(&map);
        place.place_pick(&mut map, &Pick::new(Family::Building, 5, "Sawmill"), (1, 1));
        place.place_pick(
            &mut map,
            &Pick::new(Family::Unit, 300, "Three hundred"),
            (2, 2),
        );
        place.place_pick(&mut map, &Pick::new(Family::Object, 0x180, "Rock"), (3, 3));
        let set = placed_set(&place, &map);
        assert!(set.contains(Kind::Buildings, 5));
        assert!(set.contains(Kind::Units, 300));
        assert!(set.contains(Kind::Objects, 0x180));
        assert_eq!(set.len(), 3);
        assert!(!set.contains(Kind::Units, 5), "a building is not a unit");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The loader's refusal is the game's own range test, and it only concerns objects.
    #[test]
    fn the_loader_refusal_is_the_games_range() {
        assert!(!placeable(Kind::Objects, 0x10));
        assert!(placeable(Kind::Objects, 0x180));
        assert!(placeable(Kind::Units, 0x10));
        assert!(placeable(Kind::Buildings, 0x10));
    }

    /// The pane shows the family the author opened, and defaults to Buildings (UX-15: the palette
    /// is always there, never a fold that has to be found first).
    #[test]
    fn the_pane_defaults_to_buildings_and_follows_the_open_tab() {
        let mut state = PlaceState::new();
        assert_eq!(shown_family(&state), Family::Building);
        state.open_category = Some(Family::Unit);
        assert_eq!(shown_family(&state), Family::Unit);
        assert_eq!(TABS.len(), 3);
        assert_eq!(kind_of(Family::Portal), None);
        assert_eq!(kind_of(Family::StartPoint), None);
    }

    /// The palettes draw headless with the shared catalogue loaded (corpus-skipped): the tabs, the
    /// favourites and the grid render without a panic.
    #[test]
    fn the_palettes_draw_with_the_catalogue() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            eprintln!("skipped: SPELLFORCE_INSTALL absent");
            return;
        };
        let mut place = PlaceState::new();
        let mut catalog = CatalogState::new();
        if let Err(e) = catalog.load_install(std::path::Path::new(&install)) {
            eprintln!("skipped: the catalogue does not load: {e}");
            return;
        }
        let dir = std::env::temp_dir().join("openforce-place-palette-draw");
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("draw.map");
        std::fs::write(&path, crate::place::model::tests_support::sample_map()).expect("write");
        let map = crate::terrain::map::OpenMap::open(&path).expect("opens");
        place.load(&map);
        place.favourites.push((Family::Building, 5));
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            pane(ui, &mut place, &mut catalog, &map);
        });
        assert!(!output.shapes.is_empty(), "the palettes drew nothing");
        output.textures_delta.clear();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

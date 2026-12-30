// SPDX-License-Identifier: GPL-3.0-or-later
//! Placing what a map holds: buildings, units, objects, monuments, portals and start points.
//!
//! # The pieces
//!
//! * [`model`] — [`model::PlaceState`] over the map's placement records: select, place, move,
//!   delete, rotate, duplicate, one undo history, and the chunk edits a save owes. It also holds
//!   the install's database and catalogue, the text index and the project's mod folder.
//! * [`palette`] — the right bar's three grids: the shared catalogue's icon grid
//!   (`crate::catalog`), plus the start-point marker, the placed set and the types the map loader
//!   refuses.
//! * [`details`] — the left bar's instance details.
//! * [`art`] — the unit models and their cache.
//! * [`scene`] — the viewport's figures, start-point markers, selection and ghost.
//!
//! # What the shell calls (the merge wiring)
//!
//! ```ignore
//! // When a map opens: place::state(&mut editor.place, map, install, project_dir);
//! // Left bar:   place::details(ui, &mut editor.place, map);
//! // Right bar:  place::categories(ui, &mut editor.place, map, &mut editor.catalog);
//! // Viewport:   editor.place.hover = map_cell_under_the_pointer;  // the terrain picker's cell
//! //             place::handle_input(ctx, &mut editor.place, map);
//! // Scene:      place::scene::append(&mut scene, &mut editor.place, map, heights, side, art);
//! //             place::scene::sync(&mut scene, &mut renderer, &mut editor.place, map, heights, side);
//! // Signature:  hash editor.place.scene_signature() and editor.place.epoch() so a structural
//! //             edit rebuilds and a drag does not.
//! ```
//!
//! Panels are the shell's: every function here takes a `ui` and draws its content into it.

pub mod art;
pub mod details;
pub mod model;
pub mod overrides;
pub mod palette;
pub mod scene;

pub use model::{Family, Pick, PlaceState, Selection};

use std::path::Path;

use crate::terrain::map::OpenMap;

/// Read the placement records of the open map, the install's database (once) and the project's
/// mod folder (where a new start-point text row goes).
pub fn state(
    place: &mut PlaceState,
    map: &OpenMap,
    install: Option<&Path>,
    mod_dir: Option<&Path>,
) {
    place.set_install(install, mod_dir);
    place.load(map);
}

/// The left bar's content: the selected placement's instance details, with a placed unit's
/// overridable stats when the data document is loaded (`doc`, the Data tab's one document).
pub fn details(
    ui: &mut egui::Ui,
    place: &mut PlaceState,
    map: &mut OpenMap,
    doc: Option<&mut crate::dbedit::model::TableDoc>,
) -> bool {
    let edited = details::instance_details(ui, place, map, doc);
    if edited {
        place.sync(map);
    }
    edited
}

/// The viewport's placement input: a click places or selects, a held button drags the selected
/// record, Ctrl+wheel turns the held type or the selection, Shift+wheel explains that nothing is
/// stored to size, Del deletes, Ctrl+D duplicates, Ctrl+C/V copy and paste the selection
/// (EDAUD-48), Tab cycles the records under the cursor and Esc lets go. Every key is ignored
/// while a text field has the keyboard (EDAUD-27).
///
/// The shell calls this only while the placement tool owns the pointer: the terrain brush must
/// not take the same click (the Map tab switches its tool while a pick is held).
/// Returns whether an edit was made (the shell's undo routing and the scene's signature).
pub fn handle_input(ctx: &egui::Context, place: &mut PlaceState, map: &mut OpenMap) -> bool {
    // While a text field has the keyboard it owns the keys and its own undo (EDAUD-27): Esc,
    // Del, Ctrl+D and Tab stay with the field, like the arrow keys below.
    let typing = crate::ui::shortcuts::typing(ctx);
    // A picker's armed cell pick (EDAUD-23): the click's cell is delivered and nothing is
    // placed or selected; Esc lets go without a cell, wherever the pointer hovers.
    if place.cell_pick {
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            place.cell_pick = false;
            place.status = Some("the cell pick is cancelled".to_string());
            return false;
        }
        if let Some(hover) = place.hover {
            if ctx.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary)) {
                place.cell_pick = false;
                place.picked_cell = Some(hover);
                place.status = Some(format!("cell {},{} picked", hover.0, hover.1));
            }
        }
        return false;
    }
    // Esc first lets go of the held type, then clears the selection.
    if !typing && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        if place.held.take().is_some() {
            place.status = Some("let go: the cursor selects again".to_string());
        } else {
            place.clear_selection();
        }
        place.drag = false;
        place.box_from = None;
        return false;
    }
    let Some(hover) = place.hover else {
        place.verdict = model::valid::Verdict::Ok;
        return false;
    };
    let mut edited = false;
    if !typing {
        if ctx.input(|i| i.key_pressed(egui::Key::Delete)) {
            edited |= place.delete_selected(map);
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::D)) {
            edited |= place.duplicate_selected(map);
        }
        // The placement clipboard (EDAUD-48): Ctrl+C copies the selection with its group, Ctrl+V
        // pastes it at the cursor - one edit, judged by the same placement rule, in this map or
        // across maps (the clipboard survives a map change).
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::C)) {
            place.copy_selection(map);
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::V)) {
            edited |= place.paste_clipboard(map, hover);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Tab)) {
            place.cycle_at(map, hover);
        }
    }
    // The wheel: Ctrl turns, Shift says why it cannot size. A plain wheel stays the camera's.
    let (scroll, ctrl, shift) = ctx.input(|i| {
        (
            i.smooth_scroll_delta.y,
            i.modifiers.command || i.modifiers.ctrl,
            i.modifiers.shift,
        )
    });
    // Kitbashing keys (EDITOR-PLACE-06), only while no text field has the keyboard: the arrows
    // nudge the selection one cell, `[` / `]` turn it (or the held type) by 15 degrees, Shift
    // makes the turn 1 degree. A cell and a whole degree are the finest the record stores.
    if !typing {
        let (dx, dy, turn, fine) = ctx.input(|i| {
            let pressed = |key| i32::from(i.key_pressed(key));
            (
                pressed(egui::Key::ArrowRight) - pressed(egui::Key::ArrowLeft),
                pressed(egui::Key::ArrowDown) - pressed(egui::Key::ArrowUp),
                pressed(egui::Key::CloseBracket) - pressed(egui::Key::OpenBracket),
                i.modifiers.shift,
            )
        });
        if (dx, dy) != (0, 0) && place.held.is_none() {
            edited |= place.nudge_selected(map, dx, dy);
        }
        if turn != 0 {
            let delta = turn * if fine { 1 } else { 15 };
            edited |= if place.held.is_some() {
                place.rotate_held(delta)
            } else {
                place.rotate_selected(map, delta)
            };
        }
    }
    if scroll.abs() > 0.0 && ctrl {
        // A notch is about 50 points; 15° per notch (1° with Shift), the angle written as whole
        // degrees.
        let notches = (scroll / 50.0).round();
        if notches != 0.0 {
            let delta = (notches as i32) * if shift { 1 } else { 15 };
            edited |= if place.held.is_some() {
                place.rotate_held(delta)
            } else {
                place.rotate_selected(map, delta)
            };
        }
    } else if scroll.abs() > 0.0 && shift {
        place.status = Some(place.sizing_note().to_string());
    }
    // The pointer. Holding a type: a click places it where the rule allows (EDITOR-PLACE-03).
    // Holding nothing: the selector (EDITOR-PLACE-01) - a click selects, Shift+click adds or
    // removes, a press on a selected record drags the whole group cell by cell, a press on empty
    // ground drags a box.
    let (pressed, down, released, shift, pointer) = ctx.input(|i| {
        (
            i.pointer.button_pressed(egui::PointerButton::Primary),
            i.pointer.button_down(egui::PointerButton::Primary),
            i.pointer.button_released(egui::PointerButton::Primary),
            i.modifiers.shift,
            i.pointer.hover_pos(),
        )
    });
    place.refresh_verdict(map);
    if place.held.is_some() {
        ctx.set_cursor_icon(if place.verdict.is_invalid() {
            egui::CursorIcon::NotAllowed
        } else {
            egui::CursorIcon::Crosshair
        });
        if pressed {
            edited |= place.place(map, hover);
            place.dragging = false;
        }
        if let Some(pos) = pointer {
            verdict_label(ctx, place, pos);
        }
        return edited;
    }
    let under = place.pick(map, hover, 1);
    if under != Selection::None && !place.dragging && place.box_from.is_none() {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if pressed {
        if shift {
            if under == Selection::None {
                place.box_from = pointer.map(|pos| (hover, pos));
            } else {
                place.toggle_at(map, hover);
            }
            place.dragging = false;
        } else if under == Selection::None {
            place.box_from = pointer.map(|pos| (hover, pos));
            place.dragging = false;
        } else {
            if !place.is_selected(under) {
                place.clear_selection();
                place.selection = under;
            } else if place.selection != under {
                // The pressed record leads the drag; the rest of the group follows it.
                let old = place.selection;
                place.group.retain(|s| *s != under);
                place.group.push(old);
                place.selection = under;
            }
            place.dragging = true;
            place.drag_cell = Some(hover);
        }
    } else if place.dragging && down {
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        if place.drag_cell != Some(hover) && place.selection != Selection::None {
            if place.move_selected(map, hover) {
                edited = true;
            }
            place.drag_cell = Some(hover);
        }
    } else if let Some((from, start)) = place.box_from {
        if down {
            if let Some(pos) = pointer {
                box_overlay(ctx, start, pos);
            }
        }
        if released || !down {
            let moved = pointer.is_some_and(|pos| pos.distance(start) > BOX_THRESHOLD);
            if moved || from != hover {
                let n = place.select_box(map, from, hover, shift);
                place.status = Some(format!(
                    "{n} record{} in the box",
                    crate::ui::widgets::plural_suffix(n)
                ));
            } else if !shift {
                place.clear_selection();
            }
            place.box_from = None;
        }
    }
    if !down {
        place.dragging = false;
        place.drag_cell = None;
    }
    edited
}

/// How far the pointer must travel for a press on empty ground to be a box, points.
const BOX_THRESHOLD: f32 = 4.0;

/// The selector's box: a translucent rectangle between the press and the pointer.
fn box_overlay(ctx: &egui::Context, a: egui::Pos2, b: egui::Pos2) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::NULL.with("place-box"),
    ));
    let rect = egui::Rect::from_two_pos(a, b);
    painter.rect_filled(rect, 0.0, crate::ui::style::EMBER_FORGE.selection_fill);
    painter.rect_stroke(
        rect,
        0.0,
        egui::Stroke::new(1.0, crate::ui::style::EMBER_FORGE.blue),
        egui::StrokeKind::Inside,
    );
}

/// The held type's verdict at the pointer: a red "cannot place" or an amber warning, next to the
/// cursor, so a refused click is never silent.
fn verdict_label(ctx: &egui::Context, place: &PlaceState, pos: egui::Pos2) {
    let (text, colour) = match &place.verdict {
        model::valid::Verdict::Ok => return,
        model::valid::Verdict::Warn(why) => (why.clone(), crate::ui::style::EMBER_FORGE.warn),
        model::valid::Verdict::Invalid(why) => (
            format!("Cannot place: {why}"),
            crate::ui::style::EMBER_FORGE.error,
        ),
    };
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::NULL.with("place-verdict"),
    ));
    let font = egui::FontId::proportional(13.0);
    let galley = painter.layout_no_wrap(text, font, colour);
    let at = pos + egui::vec2(18.0, 14.0);
    let rect = egui::Rect::from_min_size(at, galley.size()).expand(4.0);
    painter.rect_filled(rect, 3.0, crate::ui::style::EMBER_FORGE.scrim);
    painter.galley(at, galley, colour);
}

/// The scripted run's placement steps (a capture's driver):
///
/// * `pick:<buildings|units|objects>:<id>` — hold a catalogue row;
/// * `open:<buildings|units|objects|none>` — open one palette (or close them);
/// * `start:<name>` — hold the start-point marker under a name;
/// * `at:<x>,<y>` — place the held pick;
/// * `select:<x>,<y>` — select the record at a cell;
/// * `cycle:<x>,<y>` — the next record under a cell;
/// * `rotate:<degrees>` — the selected record's absolute angle;
/// * `overlap:<on|off>`, `blocking:<on|off>` — Allow overlap, Show blocking footprint;
/// * `nudge:<dx>,<dy>` — the selection by whole cells;
/// * `delete`, `duplicate`, `undo`, `redo`;
/// * `focus:<x>,<y>` — put a cell in the focus request (the camera).
///
/// Every step ends with the state synced into the map, exactly as a click does.
pub fn script_step(place: &mut PlaceState, map: &mut OpenMap, text: &str) -> Result<(), String> {
    let (verb, rest) = text.split_once(':').unwrap_or((text, ""));
    let cell = |rest: &str| -> Result<(u16, u16), String> {
        let (x, y) = rest
            .split_once(',')
            .ok_or_else(|| format!("{rest:?} is not x,y"))?;
        let x = x.trim().parse::<u16>().map_err(|e| e.to_string())?;
        let y = y.trim().parse::<u16>().map_err(|e| e.to_string())?;
        Ok((x, y))
    };
    match verb {
        "pick" => {
            let (kind, id) = rest
                .split_once(':')
                .ok_or_else(|| format!("pick needs <kind>:<id>, got {rest:?}"))?;
            let family = match kind {
                "buildings" | "building" => Family::Building,
                "units" | "unit" => Family::Unit,
                "objects" | "object" => Family::Object,
                "monuments" | "monument" => Family::Monument,
                other => return Err(format!("{other:?} is not a palette")),
            };
            let id = id.trim().parse::<u16>().map_err(|e| e.to_string())?;
            // As a palette click does: the type is held and joins "Recently used".
            place.hold_pick(family, id);
            Ok(())
        }
        "open" => {
            place.open_category = match rest.trim().to_ascii_lowercase().as_str() {
                "buildings" | "building" => Some(Family::Building),
                "units" | "unit" => Some(Family::Unit),
                "objects" | "object" => Some(Family::Object),
                "none" => None,
                other => return Err(format!("{other:?} is not a palette")),
            };
            Ok(())
        }
        "start" => {
            place.new_start_name = rest.to_string();
            place.held = Some(Pick::new(
                Family::StartPoint,
                0,
                if rest.is_empty() {
                    "Start point".to_string()
                } else {
                    format!("Start point \"{rest}\"")
                },
            ));
            Ok(())
        }
        "at" => {
            let at = cell(rest)?;
            if place.place(map, at) {
                Ok(())
            } else {
                Err(place
                    .status
                    .clone()
                    .unwrap_or_else(|| "nothing placed".to_string()))
            }
        }
        "select" => {
            let at = cell(rest)?;
            place.select_at(map, at);
            Ok(())
        }
        "selectfirst" => {
            // `selectfirst:<family>`: the first record of a family (a capture's deterministic
            // selection: a shipped map's first building is there on every run).
            let family = match rest.trim() {
                "buildings" | "building" => Family::Building,
                "units" | "unit" => Family::Unit,
                "objects" | "object" => Family::Object,
                "monuments" | "monument" => Family::Monument,
                "portals" | "portal" => Family::Portal,
                "startpoints" | "start" => Family::StartPoint,
                other => return Err(format!("{other:?} is not a placement family")),
            };
            let count = match family {
                Family::Building => map.start_buildings().len(),
                other => place.count(other),
            };
            if count == 0 {
                return Err(format!("the map has no {}", family.label().to_lowercase()));
            }
            place.clear_selection();
            place.selection = Selection::at(family, 0);
            if let Some((x, y)) = place.cell_of(map, place.selection) {
                place.focus_request = Some((x, y));
            }
            Ok(())
        }
        "cycle" => {
            let at = cell(rest)?;
            place.cycle_at(map, at);
            Ok(())
        }
        "rotate" => {
            let angle: u16 = rest.trim().parse().map_err(|e| format!("{e}"))?;
            if place.set_selected_angle(map, angle) {
                Ok(())
            } else {
                Err(place
                    .status
                    .clone()
                    .unwrap_or_else(|| "nothing turned".to_string()))
            }
        }
        "overlap" => {
            place.allow_overlap = !rest.trim().eq_ignore_ascii_case("off");
            Ok(())
        }
        "blocking" => {
            place.show_blocking = !rest.trim().eq_ignore_ascii_case("off");
            Ok(())
        }
        "nudge" => {
            let (dx, dy) = rest
                .split_once(',')
                .ok_or_else(|| format!("{rest:?} is not dx,dy"))?;
            let dx = dx.trim().parse::<i32>().map_err(|e| e.to_string())?;
            let dy = dy.trim().parse::<i32>().map_err(|e| e.to_string())?;
            if place.nudge_selected(map, dx, dy) {
                Ok(())
            } else {
                Err(place
                    .status
                    .clone()
                    .unwrap_or_else(|| "nothing nudged".to_string()))
            }
        }
        "delete" => {
            if place.delete_selected(map) {
                Ok(())
            } else {
                Err("nothing deleted".to_string())
            }
        }
        "duplicate" => {
            if place.duplicate_selected(map) {
                Ok(())
            } else {
                Err("nothing duplicated".to_string())
            }
        }
        "copy" => {
            // The clipboard (EDAUD-48): Ctrl+C as a scripted step, so a capture can show a
            // paste.
            place.copy_selection(map);
            Ok(())
        }
        "paste" => {
            // `paste:X,Y`: Ctrl+V at a cell as a scripted step (EDAUD-48).
            let at = cell(rest)?;
            if place.paste_clipboard(map, at) {
                Ok(())
            } else {
                Err(place
                    .status
                    .clone()
                    .unwrap_or_else(|| "nothing pasted".to_string()))
            }
        }
        "undo" => {
            if place.undo(map) {
                Ok(())
            } else {
                Err("nothing to undo".to_string())
            }
        }
        "redo" => {
            if place.redo(map) {
                Ok(())
            } else {
                Err("nothing to redo".to_string())
            }
        }
        "drag" => {
            // `drag:<family>:<id>` starts a palette drag (UX-15): the type is held and the ghost
            // follows the hover; `drop` releases it over the hovered cell.
            let (kind, id) = rest
                .split_once(':')
                .ok_or_else(|| format!("drag needs <kind>:<id>, got {rest:?}"))?;
            let family = match kind {
                "buildings" | "building" => Family::Building,
                "units" | "unit" => Family::Unit,
                "objects" | "object" => Family::Object,
                "monuments" | "monument" => Family::Monument,
                other => return Err(format!("{other:?} is not a palette")),
            };
            let id = id.trim().parse::<u16>().map_err(|e| e.to_string())?;
            place.begin_drag(family, id);
            Ok(())
        }
        "drop" => {
            // `drop` places the dragged type at the hovered cell, as letting go over the map does.
            let Some(hover) = place.hover else {
                return Err("drop: hover a cell first (place:hover:X,Y)".to_string());
            };
            if place.drop_at(map, hover) {
                Ok(())
            } else {
                Err(place
                    .status
                    .clone()
                    .unwrap_or_else(|| "nothing placed".to_string()))
            }
        }
        "favourite" => {
            // `favourite:<family>:<id>` stars or unstars a type (the palette's right-click).
            let (kind, id) = rest
                .split_once(':')
                .ok_or_else(|| format!("favourite needs <kind>:<id>, got {rest:?}"))?;
            let family = match kind {
                "buildings" | "building" => Family::Building,
                "units" | "unit" => Family::Unit,
                "objects" | "object" => Family::Object,
                "monuments" | "monument" => Family::Monument,
                other => return Err(format!("{other:?} is not a palette")),
            };
            let id = id.trim().parse::<u16>().map_err(|e| e.to_string())?;
            place.toggle_favourite(family, id);
            Ok(())
        }
        "focus" => {
            let at = cell(rest)?;
            place.focus_request = Some(at);
            Ok(())
        }
        "hover" => {
            // What the pointer does while it is over the viewport (a capture has no pointer).
            // `place:hover:none` clears it.
            if rest.trim().eq_ignore_ascii_case("none") {
                place.scripted_hover = None;
                place.hover = None;
                return Ok(());
            }
            let at = cell(rest)?;
            place.scripted_hover = Some(at);
            place.hover = Some(at);
            Ok(())
        }
        other => Err(format!("unknown placement step {other:?}")),
    }
}

/// The scripted override of the selected unit's stat, `stat:<field>=<value>` (a capture's driver;
/// the left bar's field does the same): `stat:Level=37`, `stat:ACBase=55`, `stat:Level=reset`.
pub fn script_stat(
    place: &mut PlaceState,
    map: &mut OpenMap,
    doc: Option<&mut crate::dbedit::model::TableDoc>,
    text: &str,
) -> Result<(), String> {
    let doc = doc.ok_or("the game data is not loaded (database:INSTALL first)")?;
    let Selection::Unit(index) = place.selection else {
        return Err("select a placed unit first".to_string());
    };
    let (name, value) = text
        .split_once('=')
        .ok_or_else(|| format!("stat needs <field>=<value>, got {text:?}"))?;
    let field = overrides::stat_fields(doc)
        .into_iter()
        .find(|f| f.name.eq_ignore_ascii_case(name.trim()))
        .ok_or_else(|| format!("{name:?} is not a unit stat"))?;
    overrides::adopt(place, doc);
    let unit = place
        .unit_records()
        .get(index)
        .map(|r| r.unit)
        .ok_or("no such unit")?;
    let shared = place.units_naming(unit) > 1;
    let target = if value.trim().eq_ignore_ascii_case("reset") {
        match overrides::reset_field(doc, unit, shared, &field)? {
            overrides::AfterReset::Keep(id) | overrides::AfterReset::Base(id) => id,
        }
    } else {
        let value: i64 = value.trim().parse().map_err(|e| format!("{e}"))?;
        overrides::set_override(doc, unit, shared, &field, value.into())?
    };
    if target != unit {
        place.created_variants.insert(target);
        place.set_unit_type(map, index, target);
    }
    place.variants_dirty = true;
    overrides::refresh_alias(place, doc);
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The scripted `open:` step opens one palette and closes it again: a capture (and the owner's
    /// demo) can reach the grid without a click.
    #[test]
    fn the_open_step_opens_and_closes_a_palette() {
        let dir = std::env::temp_dir().join("openforce-place-open-step");
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("open.map");
        std::fs::write(&path, model::tests_support::sample_map()).expect("write");
        let mut map = crate::terrain::map::OpenMap::open(&path).expect("opens");
        let mut place = PlaceState::new();
        place.load(&map);
        script_step(&mut place, &mut map, "open:buildings").expect("opens buildings");
        assert_eq!(place.open_category, Some(Family::Building));
        script_step(&mut place, &mut map, "open:units").expect("opens units");
        assert_eq!(place.open_category, Some(Family::Unit));
        script_step(&mut place, &mut map, "open:none").expect("closes");
        assert_eq!(place.open_category, None);
        assert!(script_step(&mut place, &mut map, "open:spells").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A scripted hover is kept apart from the terrain's real one: the shell lays it over an
    /// empty pointer every frame, and `hover:none` lets go of it.
    #[test]
    fn a_scripted_hover_is_kept_until_it_is_cleared() {
        let dir = std::env::temp_dir().join("openforce-place-hover-step");
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("hover.map");
        std::fs::write(&path, model::tests_support::sample_map()).expect("write");
        let mut map = crate::terrain::map::OpenMap::open(&path).expect("opens");
        let mut place = PlaceState::new();
        place.load(&map);
        script_step(&mut place, &mut map, "hover:3,4").expect("hovers");
        assert_eq!(place.scripted_hover, Some((3, 4)));
        // The shell's per-frame wiring: the scripted hover wins over the pointer's own.
        let terrain_hover: Option<(u16, u16)> = Some((9, 9));
        place.hover = place.scripted_hover.or(terrain_hover);
        assert_eq!(place.hover, Some((3, 4)));
        script_step(&mut place, &mut map, "hover:none").expect("lets go");
        assert_eq!((place.scripted_hover, place.hover), (None, None));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
